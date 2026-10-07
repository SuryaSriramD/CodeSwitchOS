use super::*;
#[test]
fn no_legacy_fixture_profile_exception_for_supervisor_original_owner() {
    let f = crate::qualification::supervisor_tests::Fixture::new();
    let registration = f.unqualified_registration();
    assert!(SupervisorAdmission::new(
        AdmissionService::new(&f.service.store),
        &f.session,
        registration
    )
    .is_err());
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap()
        .supervisor_runs
        .is_empty());
}
#[test]
fn execution_fence_retains_prepared_action_and_blocks_new_same_team_run() {
    use crate::execution::{ExecutionActionState, ExecutionOperation, SupervisorRunState};
    let f = crate::supervisor_instructions::tests::Fixture::new(
        codeswitch_providers::ChargeExposure::SubscriptionOnly,
        4,
    );
    let prepared = f.supervisor();
    let AdmissionSubject::Supervisor {
        run_id,
        generation,
        action_id,
    } = prepared.subject
    else {
        unreachable!()
    };
    let before = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let bindings = before.supervisor_runs[&run_id].bindings.clone();
    f.execution(ExecutionOperation::FenceSupervisor {
        run_id,
        generation,
        runner_instance: prepared.runner,
    });
    let state = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let run = &state.supervisor_runs[&run_id];
    assert_eq!(run.state, SupervisorRunState::ReconciliationRequired);
    assert_eq!(
        run.actions[&action_id].state,
        ExecutionActionState::Prepared
    );
    assert!(run.close_evidence.is_none());
    assert!(state.runs.is_empty());
    assert!(ExecutionAuthority::new(&f.store)
        .execute(
            &f.session,
            &crate::execution::ExecutionCommand {
                command_id: "blocked-new-run".into(),
                expected_revision: state.revision,
                operation: ExecutionOperation::RegisterSupervisor {
                    run_id: Uuid::new_v4(),
                    bindings
                }
            }
        )
        .is_err());
}
#[test]
fn execution_fence_rejects_foreign_runner_and_marks_only_dispatched_unknown() {
    use crate::execution::{ExecutionActionState, ExecutionOperation};
    let f = crate::supervisor_instructions::tests::Fixture::new(
        codeswitch_providers::ChargeExposure::SubscriptionOnly,
        4,
    );
    let prepared = f.supervisor();
    let AdmissionSubject::Supervisor {
        run_id,
        generation,
        action_id,
    } = prepared.subject
    else {
        unreachable!()
    };
    let authority = ExecutionAuthority::new(&f.store);
    assert!(authority
        .execute(
            &f.session,
            &crate::execution::ExecutionCommand {
                command_id: "wrong-runner-fence".into(),
                expected_revision: authority.snapshot().unwrap().revision,
                operation: ExecutionOperation::FenceSupervisor {
                    run_id,
                    generation,
                    runner_instance: Uuid::new_v4()
                }
            }
        )
        .is_err());
    f.execution(ExecutionOperation::MarkSupervisorDispatched {
        run_id,
        generation,
        action_id,
        dispatch_id: Uuid::new_v4(),
    });
    f.execution(ExecutionOperation::FenceSupervisor {
        run_id,
        generation,
        runner_instance: prepared.runner,
    });
    assert_eq!(
        authority.snapshot().unwrap().supervisor_runs[&run_id].actions[&action_id].state,
        ExecutionActionState::Unknown
    );
}

#[test]
fn exact_reference_predicate_rejects_reenrollment_without_promoting_qualification() {
    // Isolated predicate coverage: no successful production guard or native
    // owner can be built from this deliberately ineligible file-only fixture.
    let f = crate::qualification::supervisor_tests::Fixture::new();
    let original = f.unqualified_registration();
    assert!(require_reference(Some(original.reference()), &original).is_ok());
    assert!(require_reference(None, &original).is_err());
    for change_id in [true, false] {
        let changed =
            crate::qualification::supervisor_tests::changed_reference(&original, change_id);
        assert!(require_reference(Some(changed.reference()), &original).is_err());
        assert!(require_reference(Some(original.reference()), &changed).is_err());
    }
    assert!(SupervisorAdmission::new(
        AdmissionService::new(&f.service.store),
        &f.session,
        original
    )
    .is_err());
    assert!(ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap()
        .supervisor_runs
        .is_empty());
}
