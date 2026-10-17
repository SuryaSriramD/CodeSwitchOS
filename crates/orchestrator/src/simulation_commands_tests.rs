use super::*;
fn fixture() -> (
    tempfile::TempDir,
    CoordinatorService,
    CoreSession,
    codeswitch_storage::RetainedApplicationLock,
) {
    use std::os::unix::fs::PermissionsExt;
    let dir = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let (service, session, lock) =
        crate::connections::current::tests::fixture_service(dir.path(), &[219; 32]);
    service
        .execute(Command {
            command_id: Uuid::new_v4().to_string(),
            expected_revision: 0,
            actor: Actor::User,
            operation: Operation::CreateProject {
                name: "Simulation".into(),
                root_path: dir.path().to_string_lossy().into_owned(),
            },
        })
        .unwrap();
    (dir, service, session, lock)
}
fn request() -> SimulationRequest {
    SimulationRequest {
        command_id: Uuid::new_v4(),
        expected_revision: 1,
        operation: SimulationOperation::ProposeDemoPlan {
            objective: "A bounded original simulation".into(),
            supervisor_provider: Provider::Claude,
            worker_providers: [Provider::Claude, Provider::Codex],
        },
    }
}
fn complete(
    service: &CoordinatorService,
    session: &CoreSession,
    request: &SimulationRequest,
    stop: &AtomicBool,
) -> NativeSimulationCommand {
    let mut owner = service
        .prepare_simulation_command(session, request, stop)
        .unwrap();
    for _ in 0..1000 {
        if owner.complete() {
            return owner;
        }
        service
            .advance_simulation_command(session, &mut owner, stop)
            .unwrap();
    }
    assert!(owner.complete());
    owner
}
fn count(dir: &std::path::Path) -> u64 {
    let c = rusqlite::Connection::open(dir.join("projects.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "db".repeat(32)))
        .unwrap();
    c.query_row("SELECT count(*) FROM commands", [], |r| r.get(0))
        .unwrap()
}
fn original_count(dir: &std::path::Path, command: Uuid) -> u64 {
    let c = rusqlite::Connection::open(dir.join("projects.db")).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "db".repeat(32)))
        .unwrap();
    c.query_row(
        "SELECT count(*) FROM commands WHERE command_id=?1",
        [command.to_string()],
        |r| r.get(0),
    )
    .unwrap()
}
#[test]
fn actual_prepared_transition_recovers_exact_request_and_records_project_inventory() {
    let (dir, service, session, _lock) = fixture();
    let request = request();
    let stop = AtomicBool::new(false);
    let before = count(dir.path());
    let mut owner = complete(&service, &session, &request, &stop);
    let result = service
        .simulation_command_dispatch(&session, &mut owner, &stop)
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(result.revision, 2);
    // One public original plus its private footprint and continuity receipt.
    assert_eq!(count(dir.path()), before + 3);
    assert_eq!(original_count(dir.path(), request.command_id), 1);
    assert!(service
        .simulation_command_dispatch(&session, &mut owner, &stop)
        .is_err());
    stop.store(true, Ordering::Release);
    let mut historical = service
        .prepare_simulation_command(&session, &request, &stop)
        .unwrap();
    let saved = service
        .simulation_command_dispatch(&session, &mut historical, &stop)
        .unwrap()
        .commit()
        .unwrap();
    assert_eq!(saved.revision, 2);
    // One public original plus its private footprint and continuity receipt.
    assert_eq!(count(dir.path()), before + 3);
    assert_eq!(original_count(dir.path(), request.command_id), 1);
    let proof = service
        .store
        .authenticated_latest_projection(crate::service::PROJECTION_KEY)
        .unwrap()
        .unwrap();
    assert_eq!(
        proof.ownership,
        codeswitch_storage::InventoryOwnership::project(result.project.unwrap().id)
    );
    let mut changed = request;
    changed.operation = SimulationOperation::StopTeam;
    assert!(service
        .prepare_simulation_command(&session, &changed, &stop)
        .is_err());
}
#[test]
fn actual_core_rotation_after_scan_refuses_zero_transition() {
    let (dir, service, session, _lock) = fixture();
    let request = request();
    let stop = AtomicBool::new(false);
    let mut owner = complete(&service, &session, &request, &stop);
    let _new = service.begin_execution_lifecycle().unwrap();
    let before = count(dir.path());
    assert!(service
        .simulation_command_dispatch(&session, &mut owner, &stop)
        .is_err());
    assert_eq!(count(dir.path()), before);
}

pub(crate) fn execute_fixture(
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

#[test]
fn command_digest_matches_the_native_renderer_codec() {
    let request = SimulationRequest {
        command_id: Uuid::parse_str("12345678-1234-4123-8123-123456789abc").unwrap(),
        expected_revision: 1,
        operation: SimulationOperation::ProposeDemoPlan {
            objective: "Bounded source".into(),
            supervisor_provider: Provider::Claude,
            worker_providers: [Provider::Claude, Provider::Codex],
        },
    };
    assert_eq!(
        request.digest().unwrap(),
        "e41f7b909391e10c9eb7964d23df4272b55c7b287f73e24d09c0675a17183bc5"
    );
}
