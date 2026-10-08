//! Pure historical decisions only. These fixtures create no native resource,
//! Store proof, original runner or authority from the synthetic bytes.
use super::*;
use codeswitch_storage::Projection;

fn id(n: u128) -> Uuid {
    Uuid::from_u128(n)
}
fn current() -> ExecutionSnapshot {
    ExecutionSnapshot {
        revision: 7,
        core_generation: 2,
        core_instance: Some(id(2)),
        ..ExecutionSnapshot::default()
    }
}
fn worker(run: Uuid) -> ExecutionRun {
    ExecutionRun {
        id: run,
        bindings: RunBindings {
            assignment_id: id(10),
            assignment_generation: 1,
            connection: ConnectionBinding {
                id: id(11),
                generation: 1,
                provider: ProviderKind::Codex,
                account_fingerprint: "synthetic".into(),
                runtime_version: "fixture".into(),
                configuration_digest: "a".repeat(64),
            },
            supervisor: None,
            policy_revision: 1,
            runner_instance: id(12),
        },
        lease: DurableWriterLease {
            generation: 1,
            admitted_core_generation: 2,
            scope: PhysicalScope {
                canonical_path: "/synthetic/no-resource-observation".into(),
                identity: PhysicalIdentity {
                    device: 1,
                    inode: 2,
                    created_ns: 3,
                },
                ancestors: vec![PhysicalIdentity {
                    device: 1,
                    inode: 2,
                    created_ns: 3,
                }],
            },
            state: LeaseState::Held,
        },
        actions: BTreeMap::new(),
        release_evidence: None,
    }
}
fn evaluate(
    before: &ExecutionSnapshot,
    after: &ExecutionSnapshot,
    key: &str,
    payload: Value,
    schema: i64,
) -> Result<Producer> {
    let events = [Event {
        project: EVENTS,
        kind: "executionAuthorityChanged",
        schema,
        payload: &payload,
    }];
    let original_value = serde_json::json!({});
    step(
        before,
        after,
        &Original {
            key,
            command: "native-original",
            revision: after.revision,
            value: &original_value,
            events: &events,
        },
        true,
    )
}

#[test]
fn exact_first_core_and_noop_are_observations_only() {
    let before = ExecutionSnapshot::default();
    let after = ExecutionSnapshot {
        revision: 1,
        core_generation: 1,
        core_instance: Some(id(1)),
        ..before.clone()
    };
    assert_eq!(
        evaluate(
            &before,
            &after,
            KEY,
            serde_json::json!({"type":"coreStarted","coreGeneration":1,"coreInstance":id(1)}),
            1
        )
        .unwrap(),
        Producer::Core
    );
    let value = serde_json::json!({"metadata":true});
    let original = Original {
        key: "unrelated.metadata.v1",
        command: "original-metadata",
        revision: 9,
        value: &value,
        events: &[],
    };
    assert_eq!(
        step(&after, &after, &original, false).unwrap(),
        Producer::Unchanged
    );
    let mut changed = after.clone();
    changed.last_writer_generation += 1;
    assert!(step(&after, &changed, &original, false).is_err());
}

#[test]
fn core_restart_must_retain_unknown_owner_and_preserve_released_owner() {
    let mut before = current();
    let mut held = worker(id(20));
    held.actions.insert(
        id(30),
        ExecutionAction {
            id: id(30),
            kind: ActionKind::ModelAttempt,
            state: ExecutionActionState::Dispatched,
            dispatch_id: Some(id(31)),
            result_evidence: None,
        },
    );
    before.runs.insert(held.id, held);
    let mut released = worker(id(21));
    released.lease.state = LeaseState::Released;
    released.release_evidence = Some(ReleaseEvidence {
        runner_stopped_evidence: id(40),
        workspace_reconciled_evidence: id(41),
        observing_core_generation: 2,
    });
    before.runs.insert(released.id, released);
    let mut after = before.clone();
    after.revision += 1;
    after.core_generation += 1;
    after.core_instance = Some(id(3));
    let held = after.runs.get_mut(&id(20)).unwrap();
    held.lease.state = LeaseState::ReconciliationRequired;
    held.actions.get_mut(&id(30)).unwrap().state = ExecutionActionState::Unknown;
    let event = serde_json::json!({"type":"coreStarted","coreGeneration":3,"coreInstance":id(3)});
    assert_eq!(
        evaluate(&before, &after, KEY, event.clone(), 1).unwrap(),
        Producer::Core
    );
    let mut omitted = after.clone();
    omitted.runs.remove(&id(20));
    assert!(evaluate(&before, &omitted, KEY, event.clone(), 1).is_err());
    let mut false_release = after.clone();
    false_release.runs.get_mut(&id(20)).unwrap().lease.state = LeaseState::Released;
    assert!(evaluate(&before, &false_release, KEY, event.clone(), 1).is_err());
    after.runs.get_mut(&id(21)).unwrap().lease.state = LeaseState::ReconciliationRequired;
    assert!(evaluate(&before, &after, KEY, event, 1).is_err());
}

#[test]
fn core_start_cannot_reuse_instance_skip_generation_or_invent_event_schema() {
    let before = current();
    let mut after = before.clone();
    after.revision += 1;
    after.core_generation += 1;
    after.core_instance = Some(id(3));
    let event = serde_json::json!({"type":"coreStarted","coreGeneration":3,"coreInstance":id(3)});
    assert!(evaluate(&before, &after, KEY, event.clone(), 2).is_err());
    after.core_generation += 1;
    assert!(evaluate(&before, &after, KEY, event.clone(), 1).is_err());
    after.core_generation = 3;
    after.core_instance = before.core_instance;
    assert!(evaluate(
        &before,
        &after,
        KEY,
        serde_json::json!({"type":"coreStarted","coreGeneration":3,"coreInstance":id(2)}),
        1
    )
    .is_err());
}

#[test]
fn decode_refuses_future_fields_noncanonical_snapshot_and_wrong_revision() {
    let state = current();
    let mut projection = Projection {
        revision: state.revision,
        value: serde_json::to_value(StoredExecution {
            snapshot: state.clone(),
            digest: "a".repeat(64),
        })
        .unwrap(),
    };
    assert_eq!(decode(Some(&projection)).unwrap(), state);
    projection.value["futureAuthority"] = Value::Bool(true);
    assert!(decode(Some(&projection)).is_err());
    projection
        .value
        .as_object_mut()
        .unwrap()
        .remove("futureAuthority");
    projection.value["snapshot"]["futureOwner"] = Value::Bool(true);
    assert!(decode(Some(&projection)).is_err());
    projection.value["snapshot"]
        .as_object_mut()
        .unwrap()
        .remove("futureOwner");
    projection.revision += 1;
    assert!(decode(Some(&projection)).is_err());
}

#[test]
fn worker_partition_does_not_allow_core_or_supervisor_counter_mutation() {
    let before = current();
    let mut after = before.clone();
    after.revision += 1;
    after.last_writer_generation = 1;
    after.runs.insert(id(20), worker(id(20)));
    let event = serde_json::json!({"coreGeneration":2,"operation":{"type":"reserveWriter","run_id":id(20),"root":"/synthetic/no-resource-observation","bindings":after.runs[&id(20)].bindings}});
    assert_eq!(
        evaluate(&before, &after, KEY, event.clone(), 1).unwrap(),
        Producer::Worker
    );
    after.last_supervisor_run_generation += 1;
    assert!(evaluate(&before, &after, KEY, event.clone(), 1).is_err());
    after.last_supervisor_run_generation = 0;
    after.core_instance = Some(id(99));
    assert!(evaluate(&before, &after, KEY, event, 1).is_err());
}

#[test]
fn inserted_owner_cannot_claim_another_generation_or_core() {
    let before = current();
    let mut after = before.clone();
    after.revision += 1;
    after.last_writer_generation = 1;
    after.runs.insert(id(20), worker(id(20)));
    assert!(partition(&before, &after, id(20), Producer::Worker).is_ok());
    after.runs.get_mut(&id(20)).unwrap().lease.generation = 9;
    assert!(partition(&before, &after, id(20), Producer::Worker).is_err());
    after.runs.get_mut(&id(20)).unwrap().lease.generation = 1;
    after
        .runs
        .get_mut(&id(20))
        .unwrap()
        .lease
        .admitted_core_generation = 1;
    assert!(partition(&before, &after, id(20), Producer::Worker).is_err());
    after.runs.clear();
    after.last_writer_generation = 0;
    after.last_supervisor_run_generation = 1;
    let bindings = SupervisorRunBindings {
        project_id: id(21),
        conversation_id: id(22),
        supervisor_id: id(23),
        team_id: id(24),
        supervisor_generation: 1,
        phase: SupervisorRunPhase::Planning {
            objective_revision: 1,
            draft_revision: 0,
        },
        connection: worker(id(20)).bindings.connection,
        policy_revision: 1,
        runner_instance: id(25),
    };
    after.supervisor_runs.insert(
        id(20),
        SupervisorExecutionRun {
            id: id(20),
            bindings,
            generation: 1,
            admitted_core_generation: 2,
            state: SupervisorRunState::Active,
            actions: BTreeMap::new(),
            close_evidence: None,
        },
    );
    assert!(partition(&before, &after, id(20), Producer::Supervisor).is_ok());
    after.supervisor_runs.get_mut(&id(20)).unwrap().generation = 7;
    assert!(partition(&before, &after, id(20), Producer::Supervisor).is_err());
    after.supervisor_runs.get_mut(&id(20)).unwrap().generation = 1;
    after
        .supervisor_runs
        .get_mut(&id(20))
        .unwrap()
        .admitted_core_generation = 1;
    assert!(partition(&before, &after, id(20), Producer::Supervisor).is_err());
}

#[test]
fn admission_cannot_reserve_or_accept_future_operation_and_cannot_touch_other_run() {
    let mut before = current();
    before.last_writer_generation = 1;
    let mut run = worker(id(20));
    run.actions.insert(
        id(30),
        ExecutionAction {
            id: id(30),
            kind: ActionKind::ModelAttempt,
            state: ExecutionActionState::Prepared,
            dispatch_id: None,
            result_evidence: None,
        },
    );
    before.runs.insert(id(20), run);
    let mut after = before.clone();
    after.revision += 1;
    let action = after
        .runs
        .get_mut(&id(20))
        .unwrap()
        .actions
        .get_mut(&id(30))
        .unwrap();
    action.state = ExecutionActionState::Dispatched;
    action.dispatch_id = Some(id(31));
    let event = serde_json::json!({"coreGeneration":2,"operation":{"type":"markDispatched","run_id":id(20),"writer_generation":1,"action_id":id(30),"dispatch_id":id(31)}});
    assert_eq!(
        evaluate(&before, &after, "execution.admission.v1", event.clone(), 1).unwrap(),
        Producer::Admission
    );
    let mut future = event.clone();
    future["operation"]["type"] = Value::String("markFutureDispatched".into());
    assert!(evaluate(&before, &after, "execution.admission.v1", future, 1).is_err());
    let mut extra = event.clone();
    extra["operation"]["futureGrant"] = Value::Bool(true);
    assert!(evaluate(&before, &after, "execution.admission.v1", extra, 1).is_err());
    after.runs.insert(id(21), worker(id(21)));
    assert!(evaluate(&before, &after, "execution.admission.v1", event, 1).is_err());
    assert!(evaluate(&before, &after, "execution.admission.v1", serde_json::json!({"coreGeneration":2,"operation":{"type":"reserveWriter","run_id":id(21),"root":"/synthetic","bindings":after.runs[&id(21)].bindings}}), 1).is_err());
}

#[test]
fn application_stop_cannot_hide_a_worker_or_allocate_a_generation() {
    let mut before = current();
    before.runs.insert(id(20), worker(id(20)));
    let mut after = before.clone();
    after.revision += 1;
    let command = format!("application-stop:{}", id(50));
    let value = serde_json::json!({});
    let payload = serde_json::json!({"coreGeneration":2,"source":{"key":"application.execution.stop.v1","commandId":command,"revision":1,"projectionDigest":"a".repeat(64)}});
    let events = [Event {
        project: EVENTS,
        kind: "applicationExecutionAuthorityChanged",
        schema: 1,
        payload: &payload,
    }];
    let original = Original {
        key: "application.execution.stop.v1",
        command: &command,
        revision: 1,
        value: &value,
        events: &events,
    };
    assert_eq!(
        step(&before, &after, &original, true).unwrap(),
        Producer::Application
    );
    after.runs.clear();
    assert!(step(&before, &after, &original, true).is_err());
    after = before.clone();
    after.revision += 1;
    after.last_writer_generation += 1;
    assert!(step(&before, &after, &original, true).is_err());
}

#[test]
fn unknown_primary_and_noncanonical_run_namespace_cannot_claim_execution_change() {
    let before = current();
    let mut after = before.clone();
    after.revision += 1;
    let value = serde_json::json!({});
    for key in [
        "future.execution.v1",
        "direct.chat.writer.v1.not-a-uuid",
        "integration.check.batch.v1.00000000-0000-0000-0000-000000000000",
    ] {
        let original = Original {
            key,
            command: "original",
            revision: 1,
            value: &value,
            events: &[],
        };
        assert!(step(&before, &after, &original, true).is_err());
    }
}

#[test]
fn direct_chat_original_event_and_foreign_domain_change_are_checked() {
    let before = current();
    let mut after = before.clone();
    after.revision += 1;
    after.last_writer_generation = 1;
    let run = serde_json::json!({"id":id(60),"projectId":id(61),"leases":[worker(id(60)).lease],"finished":false,"unknown":false,"humanWorkspace":true,"nativeFileOperation":true});
    after
        .direct_chat_runs
        .insert(id(60), serde_json::from_value(run.clone()).unwrap());
    let record = serde_json::json!({"revision":1,"run":run});
    let key = format!("direct.chat.writer.v1.{}", id(60));
    let command = format!("direct-chat-writer:{}:1", id(60));
    let events = [Event {
        project: "application:direct-chat-reservations",
        kind: "directChatWriterReserved",
        schema: 1,
        payload: &run,
    }];
    let original = Original {
        key: &key,
        command: &command,
        revision: 1,
        value: &record,
        events: &events,
    };
    assert_eq!(
        step(&before, &after, &original, true).unwrap(),
        Producer::DirectChat
    );
    after.runs.insert(id(70), worker(id(70)));
    assert!(step(&before, &after, &original, true).is_err());
    after.runs.clear();
    let missing = Original {
        events: &[],
        ..original
    };
    assert!(step(&before, &after, &missing, true).is_err());
}

#[test]
fn check_reservation_requires_exact_original_event_stream_and_payload() {
    let before = current();
    let mut after = before.clone();
    after.revision += 1;
    after.last_writer_generation = 1;
    let run = CheckExecutionRun {
        id: id(60),
        project_id: id(61),
        workspace_id: id(62),
        candidate_id: id(63),
        immutable_digest: "a".repeat(64),
        lease: worker(id(60)).lease,
        claim_count: 0,
        result_count: 0,
        unknown: false,
    };
    after.check_runs.insert(run.id, run.clone());
    let record = serde_json::json!({"revision":1});
    let run = serde_json::to_value(run).unwrap();
    let key = format!("integration.check.batch.v1.{}", id(60));
    let command = format!("integration-check:{}:001", id(60));
    let domain = format!("integration-check:{}", id(60));
    let mut events = [
        Event {
            project: &domain,
            kind: "integrationCheckProgress",
            schema: 1,
            payload: &record,
        },
        Event {
            project: &domain,
            kind: "integrationCheckReservation",
            schema: 1,
            payload: &run,
        },
        Event {
            project: "application:check-reservations",
            kind: "localCheckReserved",
            schema: 1,
            payload: &run,
        },
    ];
    let original = Original {
        key: &key,
        command: &command,
        revision: 1,
        value: &record,
        events: &events,
    };
    assert_eq!(
        step(&before, &after, &original, true).unwrap(),
        Producer::Check
    );
    events[1].project = "foreign-stream";
    let original = Original {
        key: &key,
        command: &command,
        revision: 1,
        value: &record,
        events: &events,
    };
    assert!(step(&before, &after, &original, true).is_err());
}

#[test]
fn scm_reconciliation_finding_cannot_be_reinterpreted_as_execution_change() {
    let before = current();
    let mut after = before.clone();
    after.revision += 1;
    after.last_writer_generation = 1;
    let owner = scm::ScmExecutionRun {
        id: id(60),
        project_id: id(61),
        request_digest: "a".repeat(64),
        leases: vec![worker(id(60)).lease],
        started: false,
        finished: false,
        unknown: false,
    };
    after.scm_runs.insert(owner.id, owner.clone());
    let key = format!("source.control.operation.v1.{}", id(60));
    let command = format!("scm:{}:1", id(60));
    let view = serde_json::json!({"requestId":id(60)});
    let record = serde_json::json!({"revision":1,"commandId":command,"owner":owner,"view":view});
    let project = id(61).to_string();
    let mut events = [Event {
        project: &project,
        kind: "sourceControlOperation",
        schema: 1,
        payload: &view,
    }];
    let original = Original {
        key: &key,
        command: &command,
        revision: 1,
        value: &record,
        events: &events,
    };
    assert_eq!(
        step(&before, &after, &original, true).unwrap(),
        Producer::SourceControl
    );
    events[0].kind = "sourceControlReconciliation";
    let original = Original {
        key: &key,
        command: &command,
        revision: 1,
        value: &record,
        events: &events,
    };
    assert!(step(&before, &after, &original, true).is_err());
}
