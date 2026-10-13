#[path = "support/simulation_command.rs"]
mod simulation_command;
use codeswitch_orchestrator::{service::CoordinatorService, *};
use codeswitch_storage::Store;

fn command(revision: u64, operation: Operation) -> Command {
    Command {
        command_id: uuid::Uuid::new_v4().to_string(),
        expected_revision: revision,
        actor: Actor::User,
        operation,
    }
}

#[test]
fn acknowledged_state_survives_reopen_and_duplicate_command_has_no_new_effects() {
    let directory = tempfile::tempdir().unwrap();
    let database = directory.path().join("events.db");
    let service = CoordinatorService::new(Store::open(&database, &[42; 32]).unwrap());
    let create = command(
        0,
        Operation::CreateProject {
            name: "Test".into(),
            root_path: directory.path().display().to_string(),
        },
    );
    let created = service.execute(create.clone()).unwrap();
    let proposal = command(
        created.revision,
        Operation::ProposeDemoPlan {
            objective: "Build login".into(),
            supervisor_provider: Provider::Codex,
            worker_providers: [Provider::Claude, Provider::Codex],
        },
    );
    let session = service.begin_execution_lifecycle().unwrap();
    let proposed = simulation_command::execute(&service, &session, proposal.clone()).unwrap();
    let approved = simulation_command::execute(
        &service,
        &session,
        command(proposed.revision, Operation::ConfirmPlan),
    )
    .unwrap();
    let advanced = simulation_command::execute(
        &service,
        &session,
        command(approved.revision, Operation::AdvanceSimulation),
    )
    .unwrap();
    let old_response = service.execute(proposal.clone()).unwrap();
    assert_eq!(
        serde_json::to_value(&proposed).unwrap(),
        serde_json::to_value(old_response).unwrap()
    );
    assert_eq!(service.snapshot().unwrap().revision, advanced.revision);
    drop(service);
    let reopened = CoordinatorService::new(Store::open(&database, &[42; 32]).unwrap());
    assert_eq!(
        serde_json::to_value(reopened.snapshot().unwrap()).unwrap(),
        serde_json::to_value(&advanced).unwrap()
    );
    let old_response = reopened.execute(create).unwrap();
    assert_eq!(old_response.revision, 1);
    assert_eq!(old_response.events.len(), 1);
    assert_eq!(
        reopened.snapshot().unwrap().events.len(),
        advanced.events.len()
    );
    assert!(!reopened.search("contract").unwrap().is_empty());
}

#[test]
fn command_identity_cannot_be_reused_with_different_input() {
    let directory = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(
        Store::open(directory.path().join("events.db"), &[42; 32]).unwrap(),
    );
    let mut create = command(
        0,
        Operation::CreateProject {
            name: "Test".into(),
            root_path: directory.path().display().to_string(),
        },
    );
    service.execute(create.clone()).unwrap();
    create.operation = Operation::StopTeam;
    assert!(service.execute(create).is_err());
    assert_eq!(service.snapshot().unwrap().revision, 1);
}

#[test]
fn rejected_commands_do_not_commit_or_publish_events() {
    let directory = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(
        Store::open(directory.path().join("events.db"), &[42; 32]).unwrap(),
    );
    assert!(service.execute(command(0, Operation::ConfirmPlan)).is_err());
    assert_eq!(service.snapshot().unwrap().revision, 0);
    assert!(service.snapshot().unwrap().events.is_empty());
}

#[test]
fn known_secrets_are_redacted_before_durable_state() {
    let directory = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(
        Store::open(directory.path().join("events.db"), &[42; 32]).unwrap(),
    );
    service
        .execute(command(
            0,
            Operation::CreateProject {
                name: "Test".into(),
                root_path: directory.path().display().to_string(),
            },
        ))
        .unwrap();
    let session = service.begin_execution_lifecycle().unwrap();
    let state = simulation_command::execute(
        &service,
        &session,
        command(
            1,
            Operation::ProposeDemoPlan {
                objective: "Use sk-proj-abcdefghijklmnopqrstuv0123456789".into(),
                supervisor_provider: Provider::Codex,
                worker_providers: [Provider::Claude; 2],
            },
        ),
    )
    .unwrap();
    assert_eq!(state.team.unwrap().objective, "Use [REDACTED]");
    assert!(!serde_json::to_string(&service.snapshot().unwrap())
        .unwrap()
        .contains("abcdefghijklmnopqrstuv"));
}

#[test]
fn concurrent_duplicate_requests_return_one_committed_response() {
    use std::sync::{Arc, Barrier};
    let directory = tempfile::tempdir().unwrap();
    let service = Arc::new(CoordinatorService::new(
        Store::open(directory.path().join("events.db"), &[42; 32]).unwrap(),
    ));
    let request = command(
        0,
        Operation::CreateProject {
            name: "Concurrent test".into(),
            root_path: directory.path().display().to_string(),
        },
    );
    let barrier = Arc::new(Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let service = Arc::clone(&service);
            let barrier = Arc::clone(&barrier);
            let request = request.clone();
            std::thread::spawn(move || {
                barrier.wait();
                serde_json::to_value(service.execute(request).unwrap()).unwrap()
            })
        })
        .collect();
    barrier.wait();
    let responses: Vec<_> = handles
        .into_iter()
        .map(|handle| handle.join().unwrap())
        .collect();
    assert_eq!(responses[0], responses[1]);
    assert_eq!(service.snapshot().unwrap().events.len(), 1);
}

#[test]
fn identical_redacted_text_does_not_hide_a_different_request() {
    let directory = tempfile::tempdir().unwrap();
    let service = CoordinatorService::new(
        Store::open(directory.path().join("events.db"), &[42; 32]).unwrap(),
    );
    let mut request = command(
        0,
        Operation::CreateProject {
            name: "sk-proj-abcdefghijklmnopqrstuv0123456789".into(),
            root_path: directory.path().display().to_string(),
        },
    );
    let first = service.execute(request.clone()).unwrap();
    assert_eq!(first.project.unwrap().name, "[REDACTED]");
    if let Operation::CreateProject { name, .. } = &mut request.operation {
        *name = "sk-proj-zyxwvutsrqponmlkjihgfedcba012345".into();
    }
    assert!(service.execute(request).is_err());
}
