//! Disposable Store bookkeeping and pure historical decisions only. Synthetic
//! native evidence IDs are fixture inputs, never actual process/backup proof.
use super::*;
const DB_KEY: [u8; 32] = [92; 32];

#[test]
fn foreign_primary_removed_inference_companion_remains_a_recovery_blocker() {
    let f = Fixture::new();
    let key = format!("worker.request.v1.{}", Uuid::new_v4());
    f.store
        .commit_with_updates(
            "fixture.foreign.inference",
            0,
            "foreign-inference-companion",
            &json!({"original":true}),
            &[],
            &[codeswitch_storage::ProjectionUpdate {
                key: key.clone(),
                expected_revision: 0,
                value: json!({"physicalOwnerMayExist":true}),
            }],
            &[],
        )
        .unwrap();
    assert!(f.observe().is_err());
    f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{key}'; DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='{key}';"));
    assert!(
        f.observe().is_err(),
        "the retained complete write footprint survives head and locator loss"
    );
}

#[test]
fn admission_primary_cannot_hide_an_extra_request_companion() {
    let f = Fixture::new();
    let key = format!("supervisor.request.v1.{}", Uuid::new_v4());
    let snapshot = AdmissionSnapshot {
        revision: 1,
        ..AdmissionSnapshot::default()
    };
    f.store
        .commit_with_updates(
            crate::admission::KEY,
            0,
            "admission-with-undeclared-companion",
            &serde_json::to_value(snapshot).unwrap(),
            &[],
            &[codeswitch_storage::ProjectionUpdate {
                key: key.clone(),
                expected_revision: 0,
                value: json!({"original":true}),
            }],
            &[],
        )
        .unwrap();
    f.corrupt(&format!("DELETE FROM projections WHERE projection_key='{key}'; DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='{key}';"));
    assert!(
        f.observe().is_err(),
        "selected primary must account for every owned-family write, not only its primary"
    );
}
struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    core: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("inference.db"), &DB_KEY).unwrap();
        let core = ExecutionAuthority::new(&store)
            .begin_core("inference-original-core", 0)
            .unwrap()
            .session;
        Self {
            directory,
            store,
            core,
        }
    }
    fn observe(&self) -> Result<InferenceReservationCensus> {
        let guard = self.store.dispatch_guard().map_err(persistence)?;
        let captured = self
            .store
            .observe_execution_continuity(&guard)
            .map_err(persistence)?;
        let heads = self
            .store
            .observe_inference_heads(&guard)
            .map_err(persistence)?;
        let result = authenticate(&captured, &heads, &self.core)?;
        self.store
            .validate_execution_continuity(&guard, &captured)
            .map_err(persistence)?;
        self.store
            .validate_inference_heads(&guard, &heads)
            .map_err(persistence)?;
        Ok(result)
    }
    fn command(&self, id: &str, operation: ExecutionOperation) {
        let authority = ExecutionAuthority::new(&self.store);
        authority
            .execute(
                &self.core,
                &ExecutionCommand {
                    command_id: id.into(),
                    expected_revision: authority.snapshot().unwrap().revision,
                    operation,
                },
            )
            .unwrap();
    }
    fn supervisor(&self) -> SupervisorExecutionRun {
        let id = Uuid::new_v4();
        self.command(
            "original-supervisor",
            ExecutionOperation::RegisterSupervisor {
                run_id: id,
                bindings: bindings(),
            },
        );
        ExecutionAuthority::new(&self.store)
            .snapshot()
            .unwrap()
            .supervisor_runs[&id]
            .clone()
    }
    fn corrupt(&self, sql: &str) {
        let c = rusqlite::Connection::open(self.directory.path().join("inference.db")).unwrap();
        c.pragma_update(None, "key", format!("x'{}'", "5c".repeat(32)))
            .unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        c.execute_batch(sql).unwrap();
    }
}
fn bindings() -> SupervisorRunBindings {
    SupervisorRunBindings {
        project_id: Uuid::new_v4(),
        conversation_id: Uuid::new_v4(),
        supervisor_id: Uuid::new_v4(),
        team_id: Uuid::new_v4(),
        supervisor_generation: 1,
        phase: SupervisorRunPhase::Planning {
            objective_revision: 1,
            draft_revision: 0,
        },
        connection: ConnectionBinding {
            id: Uuid::new_v4(),
            generation: 1,
            provider: ProviderKind::Codex,
            account_fingerprint: "b".repeat(64),
            runtime_version: "fixture".into(),
            configuration_digest: "a".repeat(64),
        },
        policy_revision: 1,
        runner_instance: Uuid::new_v4(),
    }
}
fn before(run: SupervisorExecutionRun) -> ExecutionSnapshot {
    let mut state = ExecutionSnapshot {
        revision: 2,
        core_generation: 1,
        core_instance: Some(Uuid::new_v4()),
        last_supervisor_run_generation: 1,
        ..ExecutionSnapshot::default()
    };
    state.supervisor_runs.insert(run.id, run);
    state
}
fn pure_run() -> SupervisorExecutionRun {
    SupervisorExecutionRun {
        id: Uuid::new_v4(),
        bindings: bindings(),
        generation: 1,
        admitted_core_generation: 1,
        state: SupervisorRunState::Active,
        actions: BTreeMap::new(),
        close_evidence: None,
    }
}
fn close_value(run: &SupervisorExecutionRun, evidence: &SupervisorCloseEvidence) -> Value {
    json!({"type":"reconcileSupervisor","proof":{"runId":run.id,"generation":run.generation,"runnerInstance":run.bindings.runner_instance,"evidence":evidence}})
}
fn evidence() -> SupervisorCloseEvidence {
    SupervisorCloseEvidence {
        runner_stopped_evidence: Uuid::new_v4(),
        effects_reconciled_evidence: Uuid::new_v4(),
        observing_core_generation: 1,
    }
}

#[test]
fn fresh_empty_fixed_domain_requires_actual_original_core_and_both_captures() {
    let f = Fixture::new();
    let census = f.observe().unwrap();
    assert_eq!(
        census.continuity(),
        SharedExecutionContinuityState::Complete
    );
    assert!(census.reservations().is_empty());
    let guard = f.store.dispatch_guard().unwrap();
    let captured = f.store.observe_execution_continuity(&guard).unwrap();
    let heads = f.store.observe_inference_heads(&guard).unwrap();
    let mut wrong = f.core.clone();
    wrong.generation += 1;
    assert!(authenticate(&captured, &heads, &wrong).is_err());
}
#[test]
fn projection_only_preparation_survivor_cannot_disappear_into_empty_execution() {
    let f = Fixture::new();
    f.corrupt("INSERT INTO projections VALUES('worker.request.v1.orphan',1,'{}')");
    assert!(f.observe().is_err());
}
#[test]
fn inventory_only_foreign_head_cannot_balance_a_missing_expected_head() {
    let f = Fixture::new();
    let admission = AdmissionSnapshot {
        revision: 1,
        last_command_digest: "a".repeat(64),
        ..AdmissionSnapshot::default()
    };
    f.store
        .commit_with_inventory(
            crate::admission::KEY,
            0,
            "metadata-admission",
            &serde_json::to_value(admission).unwrap(),
            &[],
            &[],
            &[],
            &codeswitch_storage::CommitInventory::project(&Uuid::new_v4().to_string(), 0),
        )
        .unwrap();
    assert_eq!(
        f.observe().unwrap().continuity(),
        SharedExecutionContinuityState::Complete
    );
    f.corrupt("DELETE FROM projections WHERE projection_key='execution.admission.v1'; DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id='execution.admission.v1'; INSERT INTO data_inventory_records(record_kind,record_id,origin_command_id,content_hash,ownership_json) VALUES('projection','worker.request.v1.orphan','metadata-admission','aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa','{\"application\":true,\"projects\":[]}');");
    let gate = f.store.dispatch_guard().unwrap();
    let original = f.store.observe_execution_continuity(&gate).unwrap();
    assert_eq!(
        original.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
    let heads = f.store.observe_inference_heads(&gate).unwrap();
    assert_eq!(heads.entries().len(), 1);
    assert!(heads.entries()[0].projection().is_none());
    assert!(authenticate(&original, &heads, &f.core).is_err());
}
#[test]
fn original_supervisor_stays_held_until_exact_native_reconciliation_record() {
    let f = Fixture::new();
    let run = f.supervisor();
    assert_eq!(
        f.observe().unwrap().reservations()[0].state,
        InferenceReservationState::Held
    );
    f.command(
        "original-supervisor-close",
        ExecutionOperation::ReconcileSupervisor {
            proof: SupervisorReconciliationProof::observed(
                &f.core,
                run.id,
                run.generation,
                run.bindings.runner_instance,
                Uuid::new_v4(),
                Uuid::new_v4(),
            ),
        },
    );
    assert_eq!(
        f.observe().unwrap().reservations()[0].state,
        InferenceReservationState::Released
    );
    // Removing the exact original registration cannot make the terminal head sufficient.
    f.corrupt("DELETE FROM commands WHERE command_id='original-supervisor'");
    assert!(
        f.observe().is_err()
            || f.observe().unwrap().continuity() != SharedExecutionContinuityState::Complete
    );
}
#[test]
fn generic_authenticated_terminal_under_fence_event_is_not_native_release() {
    let f = Fixture::new();
    let run = f.supervisor();
    let mut snapshot = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let expected = snapshot.revision;
    snapshot.revision += 1;
    snapshot.supervisor_runs.get_mut(&run.id).unwrap().state = SupervisorRunState::Closed;
    let value = serde_json::to_value(StoredExecution {
        snapshot,
        digest: "b".repeat(64),
    })
    .unwrap();
    f.store.commit(KEY, expected, "forged-terminal", &value, &[NewEvent::new(EVENTS, "executionAuthorityChanged", json!({"coreGeneration":f.core.generation(),"operation":{"type":"fenceSupervisor","run_id":run.id,"generation":run.generation,"runner_instance":run.bindings.runner_instance}}))]).unwrap();
    assert!(f.observe().is_err());
}
#[test]
fn reopen_new_core_preserves_original_unsettled_owner_and_old_core_refuses() {
    let mut f = Fixture::new();
    f.supervisor();
    let old = f.core.clone();
    let path = f.directory.path().join("inference.db");
    drop(f.store);
    f.store = Store::open(path, &DB_KEY).unwrap();
    f.core = ExecutionAuthority::new(&f.store)
        .begin_core("second-core", 2)
        .unwrap()
        .session;
    assert_eq!(
        f.observe().unwrap().reservations()[0].state,
        InferenceReservationState::RecoveryRequired
    );
    let guard = f.store.dispatch_guard().unwrap();
    let captured = f.store.observe_execution_continuity(&guard).unwrap();
    let heads = f.store.observe_inference_heads(&guard).unwrap();
    assert!(authenticate(&captured, &heads, &old).is_err());
}
#[test]
fn changed_scope_generation_or_core_in_reconciliation_never_closes_history() {
    let run = pure_run();
    let before = before(run.clone());
    let proof = evidence();
    let mut after = before.clone();
    after.revision += 1;
    after.supervisor_runs.get_mut(&run.id).unwrap().state = SupervisorRunState::Closed;
    after
        .supervisor_runs
        .get_mut(&run.id)
        .unwrap()
        .close_evidence = Some(proof.clone());
    let valid = close_value(&run, &proof);
    history::transition(&before, &after, &valid).unwrap();
    for field in ["generation", "runnerInstance", "observingCoreGeneration"] {
        let mut value = valid.clone();
        match field {
            "generation" => value["proof"][field] = json!(2),
            "runnerInstance" => value["proof"][field] = json!(Uuid::new_v4()),
            _ => value["proof"]["evidence"][field] = json!(2),
        }
        assert!(history::transition(&before, &after, &value).is_err());
    }
}
#[test]
fn unknown_or_prepared_action_prevents_even_exact_terminal_reconciliation() {
    for state in [
        ExecutionActionState::Prepared,
        ExecutionActionState::Unknown,
        ExecutionActionState::Dispatched,
    ] {
        let mut run = pure_run();
        let action = Uuid::new_v4();
        run.actions.insert(
            action,
            ExecutionAction {
                id: action,
                kind: ActionKind::ModelAttempt,
                state,
                dispatch_id: Some(Uuid::new_v4()),
                result_evidence: None,
            },
        );
        let before = before(run.clone());
        let proof = evidence();
        let mut after = before.clone();
        after.supervisor_runs.get_mut(&run.id).unwrap().state = SupervisorRunState::Closed;
        after
            .supervisor_runs
            .get_mut(&run.id)
            .unwrap()
            .close_evidence = Some(proof.clone());
        assert!(history::transition(&before, &after, &close_value(&run, &proof)).is_err());
    }
}
#[test]
fn prepared_action_cannot_gain_success_or_change_runner_from_historical_result() {
    let mut run = pure_run();
    let action = Uuid::new_v4();
    let result = Uuid::new_v4();
    run.actions.insert(
        action,
        ExecutionAction {
            id: action,
            kind: ActionKind::ModelAttempt,
            state: ExecutionActionState::Prepared,
            dispatch_id: None,
            result_evidence: None,
        },
    );
    let before = before(run.clone());
    let mut after = before.clone();
    let changed = after
        .supervisor_runs
        .get_mut(&run.id)
        .unwrap()
        .actions
        .get_mut(&action)
        .unwrap();
    changed.state = ExecutionActionState::Succeeded;
    changed.result_evidence = Some(result);
    let mut operation = json!({"type":"recordSupervisorResult","proof":{"target":{"runId":run.id,"generation":run.generation,"runnerInstance":run.bindings.runner_instance,"actionId":action,"dispatchId":null},"outcome":"succeeded","evidenceId":result,"observingCoreGeneration":1}});
    assert!(history::transition(&before, &after, &operation).is_err());
    operation["proof"]["outcome"] = json!("notExecuted");
    after
        .supervisor_runs
        .get_mut(&run.id)
        .unwrap()
        .actions
        .get_mut(&action)
        .unwrap()
        .state = ExecutionActionState::NotExecuted;
    history::transition(&before, &after, &operation).unwrap();
    operation["proof"]["target"]["runnerInstance"] = json!(Uuid::new_v4());
    assert!(history::transition(&before, &after, &operation).is_err());
}

fn worker_run() -> ExecutionRun {
    ExecutionRun {
        id: Uuid::new_v4(),
        bindings: RunBindings {
            assignment_id: Uuid::new_v4(),
            assignment_generation: 1,
            connection: bindings().connection,
            supervisor: None,
            policy_revision: 1,
            runner_instance: Uuid::new_v4(),
        },
        lease: DurableWriterLease {
            generation: 1,
            admitted_core_generation: 1,
            state: LeaseState::Held,
            scope: PhysicalScope {
                canonical_path: "/synthetic/not-opened".into(),
                identity: PhysicalIdentity {
                    device: 1,
                    inode: 2,
                    created_ns: 3,
                },
                ancestors: vec![],
            },
        },
        actions: BTreeMap::new(),
        release_evidence: None,
    }
}
#[test]
fn worker_release_is_exact_original_scope_and_evidence_not_terminal_display() {
    let run = worker_run();
    let mut before = ExecutionSnapshot {
        core_generation: 1,
        core_instance: Some(Uuid::new_v4()),
        ..ExecutionSnapshot::default()
    };
    before.runs.insert(run.id, run.clone());
    let mut after = before.clone();
    let evidence = ReleaseEvidence {
        runner_stopped_evidence: Uuid::new_v4(),
        workspace_reconciled_evidence: Uuid::new_v4(),
        observing_core_generation: 1,
    };
    after.runs.get_mut(&run.id).unwrap().lease.state = LeaseState::Released;
    after.runs.get_mut(&run.id).unwrap().release_evidence = Some(evidence.clone());
    let operation = json!({"type":"reconcileAndRelease","proof":{"runId":run.id,"writerGeneration":1,"runnerInstance":run.bindings.runner_instance,"scope":run.lease.scope,"evidence":evidence}});
    history::transition(&before, &after, &operation).unwrap();
    let mut changed = operation.clone();
    changed["proof"]["scope"]["identity"]["inode"] = json!(99);
    assert!(history::transition(&before, &after, &changed).is_err());
    let mut missing = after.clone();
    missing.runs.get_mut(&run.id).unwrap().release_evidence = None;
    assert!(history::transition(&before, &missing, &operation).is_err());
}
#[test]
fn worker_dispatch_cannot_skip_preparation_or_clear_original_unknown_action() {
    let mut run = worker_run();
    let action = Uuid::new_v4();
    let dispatch = Uuid::new_v4();
    let mut before = ExecutionSnapshot {
        core_generation: 1,
        core_instance: Some(Uuid::new_v4()),
        ..ExecutionSnapshot::default()
    };
    before.runs.insert(run.id, run.clone());
    run.actions.insert(
        action,
        ExecutionAction {
            id: action,
            kind: ActionKind::ModelAttempt,
            state: ExecutionActionState::Dispatched,
            dispatch_id: Some(dispatch),
            result_evidence: None,
        },
    );
    let mut after = before.clone();
    after.runs.insert(run.id, run.clone());
    let operation = json!({"type":"markDispatched","run_id":run.id,"writer_generation":1,"action_id":action,"dispatch_id":dispatch});
    assert!(history::transition(&before, &after, &operation).is_err());
    run.actions.get_mut(&action).unwrap().state = ExecutionActionState::Unknown;
    before.runs.insert(run.id, run);
    assert!(history::transition(&before, &after, &operation).is_err());
}

#[test]
fn native_admission_claim_remains_a_blocker_after_recorded_runner_close_until_reconciled() {
    let f = Fixture::new();
    let run = f.supervisor();
    let action = Uuid::new_v4();
    let dispatch = Uuid::new_v4();
    f.command(
        "original-action",
        ExecutionOperation::PrepareSupervisorAction {
            run_id: run.id,
            generation: run.generation,
            action_id: action,
            kind: ActionKind::ModelAttempt,
        },
    );
    let mut execution = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let revision = execution.revision;
    execution.revision += 1;
    let target = execution
        .supervisor_runs
        .get_mut(&run.id)
        .unwrap()
        .actions
        .get_mut(&action)
        .unwrap();
    target.state = ExecutionActionState::Dispatched;
    target.dispatch_id = Some(dispatch);
    let attempt = AdmittedAttempt {
        dispatch_id: dispatch,
        subject: AdmissionSubject::Supervisor {
            run_id: run.id,
            action_id: action,
            generation: run.generation,
        },
        project_id: run.bindings.project_id,
        conversation_id: run.bindings.conversation_id,
        profile_id: Uuid::new_v4(),
        profile_hash: "a".repeat(64),
        launch_command_digest: None,
        runtime_policy: None,
        connection: run.bindings.connection.clone(),
        policy_revision: 1,
        request_hash: "b".repeat(64),
        request_bytes: 12,
        context_hash: "c".repeat(64),
        input_hash: "d".repeat(64),
        intent_digest: "e".repeat(64),
        worker_slot: None,
        managed_workspace: None,
        runner_instance: run.bindings.runner_instance,
        core_instance: f.core.instance(),
        core_generation: f.core.generation(),
        mode: codeswitch_providers::InferenceMode::DirectedTurn,
        acknowledged_by: None,
        state: AdmissionState::Reserved,
        request_digest: "f".repeat(64),
        supervisor_trigger: None,
    };
    let mut admitted = AdmissionSnapshot {
        revision: 1,
        last_command_digest: attempt.request_digest.clone(),
        ..AdmissionSnapshot::default()
    };
    admitted.attempts.insert(dispatch, attempt.clone());
    // Synthetic original admission metadata only; no profile grant, permit,
    // runner, transport, input or inference is created by this fixture.
    let application = codeswitch_storage::InventoryAttribution {
        ownership: codeswitch_storage::InventoryOwnership {
            application: true,
            projects: vec![],
        },
        resources: vec![],
    };
    let project = codeswitch_storage::InventoryAttribution::project(attempt.project_id.to_string());
    let original_inventory = codeswitch_storage::CommitInventory {
        primary: application.clone(),
        command: application.clone(),
        events: vec![application.clone(), project.clone()],
        companions: BTreeMap::from([(KEY.into(), application.clone())]),
    };
    f.store.commit_with_inventory(crate::admission::KEY, 0, "original-admission", &serde_json::to_value(&admitted).unwrap(), &[
        NewEvent::new(EVENTS, "executionAuthorityChanged", json!({"coreGeneration":f.core.generation(),"operation":{"type":"markSupervisorDispatched","run_id":run.id,"generation":run.generation,"action_id":action,"dispatch_id":dispatch}})),
        NewEvent::new(attempt.project_id.to_string(), "inferenceAdmitted", json!({"dispatchId":dispatch,"subject":attempt.subject,"contextHash":attempt.context_hash})),
    ], &[ProjectionUpdate { key: KEY.into(), expected_revision: revision, value: serde_json::to_value(StoredExecution { snapshot: execution, digest: "a".repeat(64) }).unwrap() }], &[], &original_inventory).unwrap();
    admitted.revision = 2;
    admitted.attempts.get_mut(&dispatch).unwrap().state = AdmissionState::Claimed;
    f.store
        .commit_with_inventory(
            crate::admission::KEY,
            1,
            &format!("admission-claim-{dispatch}"),
            &serde_json::to_value(&admitted).unwrap(),
            &[NewEvent::new(
                attempt.project_id.to_string(),
                "transportSubmissionClaimed",
                json!({"dispatchId":dispatch,"coreGeneration":f.core.generation()}),
            )],
            &[],
            &[],
            &codeswitch_storage::CommitInventory {
                primary: application.clone(),
                command: application,
                events: vec![project],
                companions: BTreeMap::new(),
            },
        )
        .unwrap();
    assert_eq!(
        f.observe().unwrap().reservations()[0].state,
        InferenceReservationState::RecoveryRequired
    );
    f.command(
        "original-result",
        ExecutionOperation::RecordSupervisorResult {
            proof: SupervisorActionResultProof::observed(
                &f.core,
                SupervisorActionTarget {
                    run_id: run.id,
                    generation: run.generation,
                    runner_instance: run.bindings.runner_instance,
                    action_id: action,
                    dispatch_id: Some(dispatch),
                },
                ObservedOutcome::NotExecuted,
                Uuid::new_v4(),
            ),
        },
    );
    f.command(
        "original-close",
        ExecutionOperation::ReconcileSupervisor {
            proof: SupervisorReconciliationProof::observed(
                &f.core,
                run.id,
                run.generation,
                run.bindings.runner_instance,
                Uuid::new_v4(),
                Uuid::new_v4(),
            ),
        },
    );
    assert_eq!(
        f.observe().unwrap().reservations()[0].state,
        InferenceReservationState::RecoveryRequired
    );
    // Reconciliation consumes a current authenticated snapshot. Collect that
    // proof from these exact retained originals only after the independent
    // recorded runner close; it does not recreate a submission permit.
    {
        let gate = f.store.dispatch_guard().unwrap();
        let mut current = f
            .store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                codeswitch_storage::NativeNamespaceSelection::Admission,
            )
            .unwrap()
            .unwrap();
        for _ in 0..1000 {
            if current.progress().complete {
                break;
            }
            f.store
                .advance_native_namespace_current_with_dispatch(&gate, &mut current)
                .unwrap();
        }
        assert!(current.progress().complete);
    }
    crate::admission::AdmissionService::new(&f.store)
        .reconcile_reservation(&f.core, "original-admission-reconcile", 2, dispatch)
        .unwrap();
    assert_eq!(
        f.observe().unwrap().reservations()[0].state,
        InferenceReservationState::Released
    );
}

#[test]
fn reviewer_active_capacity_never_becomes_global_inference_idle() {
    use codeswitch_providers::ProviderKind;
    let f = Fixture::new();
    let project = Uuid::new_v4();
    let value = serde_json::json!([
        "CodeSwitchOS/reviewer-capacity/v1",
        project,
        ProviderKind::Codex,
        "retained-account"
    ]);
    let key = format!("{:x}", Sha256::digest(serde_json::to_vec(&value).unwrap()));
    let mut admission = AdmissionSnapshot {
        revision: 1,
        ..Default::default()
    };
    admission.reviewer_capacity.insert(
        key,
        crate::admission::reviewer::ReviewerCapacity {
            project_id: project,
            provider: ProviderKind::Codex,
            account_fingerprint: "retained-account".into(),
            active: 1,
            total: 1,
        },
    );
    f.store
        .commit(
            crate::admission::KEY,
            0,
            "retained-reviewer-capacity",
            &serde_json::to_value(admission).unwrap(),
            &[],
        )
        .unwrap();
    assert!(f.observe().is_err());
}
