use super::*;
use crate::execution::{
    ConnectionBinding, ExecutionCommand, ExecutionOperation, RunBindings, SupervisorBinding,
};
use crate::plans::{AssignmentProposal, PlanActor, PlanCommand, PlanOperation};
use codeswitch_providers::ProviderKind;
use codeswitch_runner::RunnerBinding;
use serde_json::{json, Value};
use std::sync::{Arc, Barrier};

const KEY: [u8; 32] = [29; 32];
struct Fixture {
    directory: tempfile::TempDir,
    store: Store,
    session: CoreSession,
    team: TeamPlanSnapshot,
    approval: RouteTeamUpdateCommand,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::tempdir().unwrap();
        let store = Store::open(directory.path().join("inbox.db"), &KEY).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("boot", 0)
            .unwrap()
            .session;
        let team_id = Uuid::new_v4();
        let plans = PlanRegistry::new(&store);
        let execute = |revision, operation| {
            plans
                .execute(
                    &session,
                    &PlanCommand {
                        command_id: format!("plan-{revision}"),
                        expected_revision: revision,
                        team_id,
                        actor: PlanActor::User,
                        operation,
                    },
                )
                .unwrap()
                .snapshot
        };
        execute(
            0,
            PlanOperation::Register {
                project_id: Uuid::new_v4(),
                conversation_id: Uuid::new_v4(),
                supervisor_id: Uuid::new_v4(),
                supervisor_provider: ProviderKind::Codex,
                objective: "Build a bounded shared context fixture".into(),
            },
        );
        let draft = execute(
            1,
            PlanOperation::Propose {
                expected_draft_revision: 0,
                assignments: [ProviderKind::Codex, ProviderKind::Claude]
                    .into_iter()
                    .map(|provider| AssignmentProposal {
                        id: Uuid::new_v4(),
                        worker_id: Uuid::new_v4(),
                        provider,
                        title: "Implement assigned module".into(),
                        scope: vec!["src/module.rs".into()],
                        deliverables: vec!["Reviewed module".into()],
                        acceptance_checks: vec!["Project check".into()],
                        depends_on: vec![],
                    })
                    .collect(),
            },
        )
        .draft
        .unwrap();
        let team = execute(
            2,
            PlanOperation::Approve {
                draft_revision: draft.revision,
                content_hash: draft.content_hash,
            },
        );
        let proof = store
            .load_command_evidence(&plans::projection_key(team_id), "plan-2")
            .unwrap()
            .unwrap();
        let approval = RouteTeamUpdateCommand {
            team_id,
            expected_team_revision: team.revision,
            source: TeamUpdateSource::ApprovedPlan {
                command_id: "plan-2".into(),
                event_id: proof.events[0].id.parse().unwrap(),
                event_sequence: proof.events[0].sequence,
            },
        };
        Self {
            directory,
            store,
            session,
            team,
            approval,
        }
    }
    fn service(&self) -> TeamInboxService<'_> {
        TeamInboxService::new(&self.store)
    }
    fn page(&self, recipient: &InboxRecipient) -> RecipientInboxPage {
        self.service()
            .recipient_page(
                &self.session,
                &RecipientInboxQuery {
                    recipient: recipient.clone(),
                    after: None,
                    limit: 16,
                },
            )
            .unwrap()
    }
    fn plan(&self, operation: PlanOperation) -> TeamPlanSnapshot {
        let plans = PlanRegistry::new(&self.store);
        plans
            .execute(
                &self.session,
                &PlanCommand {
                    command_id: Uuid::new_v4().to_string(),
                    expected_revision: plans.snapshot(self.team.team_id).unwrap().unwrap().revision,
                    team_id: self.team.team_id,
                    actor: PlanActor::User,
                    operation,
                },
            )
            .unwrap()
            .snapshot
    }
    /// Synthetic observations use the production execution and plan registries.
    /// They do not launch a process, enroll a profile or imply native qualification.
    fn observations(&self) -> Vec<RouteTeamUpdateCommand> {
        let assignment = &self.team.approved.as_ref().unwrap().assignments[0];
        let run_id = Uuid::new_v4();
        let action_id = Uuid::new_v4();
        let dispatch = Uuid::new_v4();
        let runner = Uuid::new_v4();
        let root = self.directory.path().join(run_id.to_string());
        std::fs::create_dir(&root).unwrap();
        let authority = ExecutionAuthority::new(&self.store);
        let apply = |operation| {
            authority
                .execute(
                    &self.session,
                    &ExecutionCommand {
                        command_id: Uuid::new_v4().to_string(),
                        expected_revision: authority.snapshot().unwrap().revision,
                        operation,
                    },
                )
                .unwrap()
                .snapshot
        };
        let reserved = apply(ExecutionOperation::ReserveWriter {
            run_id,
            root,
            bindings: RunBindings {
                assignment_id: assignment.id,
                assignment_generation: assignment.generation,
                connection: ConnectionBinding {
                    id: Uuid::new_v4(),
                    generation: 1,
                    provider: assignment.provider,
                    account_fingerprint: "a".repeat(64),
                    runtime_version: "synthetic-inbox-runtime".into(),
                    configuration_digest: "b".repeat(64),
                },
                supervisor: Some(SupervisorBinding {
                    team_id: self.team.team_id,
                    generation: self.team.supervisor_generation,
                    approved_plan_revision: self.team.approved.as_ref().unwrap().revision,
                }),
                policy_revision: 1,
                runner_instance: runner,
            },
        });
        let generation = reserved.runs[&run_id].lease.generation;
        apply(ExecutionOperation::PrepareAction {
            run_id,
            writer_generation: generation,
            action_id,
            kind: ActionKind::ModelAttempt,
        });
        apply(ExecutionOperation::MarkDispatched {
            run_id,
            writer_generation: generation,
            action_id,
            dispatch_id: dispatch,
        });
        let mut native = NativeDispatchRecord {
            revision: 0,
            last_observation_digest: String::new(),
            project_id: self.team.project_id.to_string(),
            binding: RunnerBinding {
                core_instance: self.session.instance(),
                core_generation: self.session.generation(),
                run_id,
                action_id,
                dispatch_id: dispatch,
                runner_instance: runner,
                scope: RunnerScope::ProjectWriter { generation },
                authority_digest: "c".repeat(64),
            },
            wire_digest: "d".repeat(64),
            input_digest: "e".repeat(64),
            launch_digest: "f".repeat(64),
            input_written: false,
            provider_accepted: false,
            input_echoed: false,
            native_session_id: Some("synthetic-session".into()),
            native_turn_id: None,
            provider_status: None,
            stop_requested: false,
            fault: None,
            approval_request: None,
            terminal: None,
            effects: "unknown".into(),
        };
        let mut sources = vec![];
        for kind in ["dispatchPrepared", "processStarted", "providerObserved"] {
            let previous = native.revision;
            native.revision += 1;
            let payload =
                json!({"message":"PRIVATE-WORKER-DETAIL", "claim":"all changes validated"});
            native.last_observation_digest = digest(&(kind, &payload, &native)).unwrap();
            let key = format!("native.dispatch.v1.{run_id}.{action_id}");
            let command = format!("native-observation.{dispatch}.{}", native.revision);
            self.store.commit(&key, previous, &command, &value(&native).unwrap(), &[NewEvent::new(self.team.project_id.to_string(), "nativeDispatchObserved", json!({
                "dispatchId":dispatch,"runId":run_id,"actionId":action_id,"revision":native.revision,"kind":kind,"evidenceKind":"observed","simulation":false,"payload":payload
            }))]).unwrap();
            let proof = self
                .store
                .load_command_evidence(&key, &command)
                .unwrap()
                .unwrap();
            sources.push(RouteTeamUpdateCommand {
                team_id: self.team.team_id,
                expected_team_revision: self.team.revision,
                source: TeamUpdateSource::WorkerObservation {
                    run_id,
                    action_id,
                    native_revision: native.revision,
                    event_id: proof.events[0].id.parse().unwrap(),
                    event_sequence: proof.events[0].sequence,
                },
            });
        }
        sources
    }
}

#[test]
fn approved_production_plan_has_one_atomic_update_per_recipient_and_no_delivery() {
    let f = Fixture::new();
    let first = f.service().route(&f.session, &f.approval).unwrap();
    assert!(!first.duplicate);
    assert_eq!(first.positions.len(), 3);
    let companions = first
        .positions
        .iter()
        .flat_map(|position| {
            [
                head_key(&position.recipient).unwrap(),
                entry_key(&position.recipient, position.sequence).unwrap(),
            ]
        })
        .collect::<Vec<_>>();
    crate::team_input_inventory_tests::assert_original(
        &f.store,
        f.team.project_id,
        &route_key(&first.update.update_id),
        &route_command(&first.update.update_id),
        1,
        &companions,
    );
    let retry = f.service().route(&f.session, &f.approval).unwrap();
    assert!(retry.duplicate);
    assert_eq!(retry.update, first.update);
    assert_eq!(retry.positions, first.positions);
    for position in &first.positions {
        let before = f.page(&position.recipient);
        let after = f.page(&position.recipient);
        assert_eq!(before.entries, after.entries);
        assert_eq!(before.queued_through, 1);
        assert_eq!(
            (
                before.included_through,
                before.provider_accepted_through,
                before.acknowledged_through
            ),
            (0, 0, 0)
        );
        assert_eq!(before.pending_count, 1);
        assert!(before.current_authority);
        assert!(!before.execution_available);
        assert!(!before.entries[0].update.instruction && !before.entries[0].update.simulation);
    }
    let authority = ExecutionAuthority::new(&f.store);
    let restarted = authority
        .begin_core("restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    assert!(f.service().route(&f.session, &f.approval).is_err());
    assert!(
        f.service()
            .route(&restarted, &f.approval)
            .unwrap()
            .duplicate
    );
    assert_eq!(
        f.store
            .replay(&f.team.project_id.to_string(), 0, 100)
            .unwrap()
            .iter()
            .filter(|event| event.kind == "teamInboxUpdateRouted")
            .count(),
        1
    );
}

#[test]
fn reordered_native_events_preserve_source_order_and_restrict_peer_content() {
    let f = Fixture::new();
    let sources = f.observations();
    let newer = f.service().route(&f.session, &sources[2]).unwrap();
    let older = f.service().route(&f.session, &sources[0]).unwrap();
    assert!(older.update.source.event_sequence < newer.update.source.event_sequence);
    for recipient in &newer.positions {
        let page = f.page(&recipient.recipient);
        assert_eq!(
            page.entries
                .iter()
                .map(|item| item.sequence)
                .collect::<Vec<_>>(),
            vec![1, 2]
        );
        assert_eq!(page.entries[0].update.update_id, newer.update.update_id);
        assert_eq!(page.entries[1].update.update_id, older.update.update_id);
        let bytes = serde_json::to_string(&page).unwrap();
        assert!(
            !bytes.contains("PRIVATE-WORKER-DETAIL") && !bytes.contains("all changes validated")
        );
        assert!(page
            .entries
            .iter()
            .all(|item| item.update.evidence_kind == EvidenceKind::Observed
                && item.update.source_detail_scope == InboxSourceDetailScope::AuthorAndParent));
    }
}

#[test]
fn concurrent_duplicate_owners_return_one_original_route() {
    let f = Fixture::new();
    let other = Store::open(f.directory.path().join("inbox.db"), &KEY).unwrap();
    let barrier = Arc::new(Barrier::new(2));
    let child_barrier = barrier.clone();
    let session = f.session.clone();
    let command = f.approval.clone();
    let child = std::thread::spawn(move || {
        child_barrier.wait();
        TeamInboxService::new(&other)
            .route(&session, &command)
            .unwrap()
    });
    barrier.wait();
    let own = f.service().route(&f.session, &f.approval).unwrap();
    let other = child.join().unwrap();
    assert_eq!(own.update, other.update);
    assert_eq!(own.positions, other.positions);
    assert_ne!(own.duplicate, other.duplicate);
    assert!(own
        .positions
        .iter()
        .all(|position| f.page(&position.recipient).queued_through == 1));
}

#[test]
fn commit_interruptions_leave_no_partial_fanout_and_recover_exact_ack_loss() {
    let f = Fixture::new();
    FIXTURE_FAULT.with(|fault| *fault.borrow_mut() = Some("before-route-commit"));
    assert!(f.service().route(&f.session, &f.approval).is_err());
    for recipient in f
        .service()
        .recipients(&f.session, f.team.team_id)
        .unwrap()
        .recipients
    {
        assert!(f.page(&recipient).entries.is_empty());
    }
    FIXTURE_FAULT.with(|fault| *fault.borrow_mut() = Some("after-route-commit"));
    let receipt = f.service().route(&f.session, &f.approval).unwrap();
    assert!(receipt.duplicate);
    for recipient in receipt.positions {
        assert_eq!(f.page(&recipient.recipient).queued_through, 1);
    }
}

#[test]
fn stale_parent_plan_assignment_and_cross_team_cannot_route_or_gain_history_scope() {
    let f = Fixture::new();
    let native = f.observations();
    let receipt = f.service().route(&f.session, &f.approval).unwrap();
    let worker = receipt
        .positions
        .iter()
        .find(|p| p.recipient.role == InboxRole::Worker)
        .unwrap()
        .recipient
        .clone();
    for changed in [0, 1, 2, 3] {
        let mut forged = worker.clone();
        match changed {
            0 => forged.team_id = Uuid::new_v4(),
            1 => forged.generation += 1,
            2 => forged.parent_generation = Some(88),
            _ => forged.assignment_id = Some(Uuid::new_v4()),
        }
        assert!(f
            .service()
            .recipient_page(
                &f.session,
                &RecipientInboxQuery {
                    recipient: forged,
                    after: None,
                    limit: 16
                }
            )
            .is_err());
    }
    let stopped = f.plan(PlanOperation::ReplaceSupervisor {
        supervisor_id: Uuid::new_v4(),
        provider: ProviderKind::Claude,
    });
    let mut changed = native[0].clone();
    changed.expected_team_revision = stopped.revision;
    assert!(f.service().route(&f.session, &changed).is_err());
    assert!(f.service().route(&f.session, &f.approval).is_err());
    let historical = f.page(&worker);
    assert!(!historical.current_authority);
    assert_eq!(historical.queued_through, 1);
}

#[test]
fn pages_pin_recipient_snapshot_upper_and_reject_old_core_cursors() {
    let f = Fixture::new();
    let sources = f.observations();
    let first = f.service().route(&f.session, &sources[0]).unwrap();
    f.service().route(&f.session, &sources[1]).unwrap();
    let recipient = first.positions[0].recipient.clone();
    let page = f
        .service()
        .recipient_page(
            &f.session,
            &RecipientInboxQuery {
                recipient: recipient.clone(),
                after: None,
                limit: 1,
            },
        )
        .unwrap();
    let cursor = page.next_cursor.unwrap();
    f.service().route(&f.session, &sources[2]).unwrap();
    let last = f
        .service()
        .recipient_page(
            &f.session,
            &RecipientInboxQuery {
                recipient: recipient.clone(),
                after: Some(cursor.clone()),
                limit: 16,
            },
        )
        .unwrap();
    assert_eq!(last.entries.len(), 1);
    assert_eq!(last.entries[0].sequence, 2);
    assert!(last.next_cursor.is_none());
    assert_eq!(last.queued_through, 3);
    let mut crossed = recipient.clone();
    crossed.agent_id = first.positions[1].recipient.agent_id;
    assert!(f
        .service()
        .recipient_page(
            &f.session,
            &RecipientInboxQuery {
                recipient: crossed,
                after: Some(cursor.clone()),
                limit: 1
            }
        )
        .is_err());
    let authority = ExecutionAuthority::new(&f.store);
    let session = authority
        .begin_core("restart-pages", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    assert!(f
        .service()
        .recipient_page(
            &session,
            &RecipientInboxQuery {
                recipient: recipient.clone(),
                after: Some(cursor),
                limit: 1
            }
        )
        .is_err());
    let historical = f
        .service()
        .recipient_page(
            &session,
            &RecipientInboxQuery {
                recipient,
                after: None,
                limit: 16,
            },
        )
        .unwrap();
    assert_eq!(historical.entries.len(), 3);
    assert_eq!(historical.included_through, 0);
}

#[test]
fn malformed_or_missing_original_source_and_projection_replacement_fail_closed() {
    let f = Fixture::new();
    let mut missing = f.approval.clone();
    if let TeamUpdateSource::ApprovedPlan { command_id, .. } = &mut missing.source {
        *command_id = "missing-receipt".into();
    }
    assert!(f.service().route(&f.session, &missing).is_err());
    let mut wrong = f.approval.clone();
    if let TeamUpdateSource::ApprovedPlan { event_sequence, .. } = &mut wrong.source {
        *event_sequence += 1;
    }
    assert!(f.service().route(&f.session, &wrong).is_err());
    let receipt = f.service().route(&f.session, &f.approval).unwrap();
    let recipient = &receipt.positions[0].recipient;
    let mut head = f.service().head(recipient).unwrap().unwrap();
    head.revision += 1;
    head.included_through = 1;
    f.store
        .commit(
            &head_key(recipient).unwrap(),
            1,
            "forged-inclusion",
            &value(&head).unwrap(),
            &[],
        )
        .unwrap();
    assert!(f
        .service()
        .recipient_page(
            &f.session,
            &RecipientInboxQuery {
                recipient: recipient.clone(),
                after: None,
                limit: 16
            }
        )
        .is_err());
}

#[test]
fn production_event_ingestion_retries_route_before_cursor_and_catches_native_events() {
    let f = Fixture::new();
    let request = ReconcileTeamInboxRequest {
        team_id: f.team.team_id,
        max_events: 1,
    };
    f.service().reconcile(&f.session, &request).unwrap(); // register
    f.service().reconcile(&f.session, &request).unwrap(); // propose
    FIXTURE_FAULT.with(|fault| *fault.borrow_mut() = Some("before-ingestion-checkpoint"));
    assert!(f.service().reconcile(&f.session, &request).is_err()); // approval fanout already durable
    let retried = f.service().reconcile(&f.session, &request).unwrap();
    assert_eq!(retried.routed_updates, 1);
    let checkpoint = f.service().ingestion(&f.team).unwrap();
    crate::team_input_inventory_tests::assert_original(
        &f.store,
        f.team.project_id,
        &ingestion_key(f.team.team_id),
        &checkpoint.command_id,
        0,
        &[],
    );
    let original = f.service().route(&f.session, &f.approval).unwrap();
    assert!(original.duplicate);
    assert!(original
        .positions
        .iter()
        .all(|p| f.page(&p.recipient).queued_through == 1));
    f.observations();
    let authority = ExecutionAuthority::new(&f.store);
    let session = authority
        .begin_core("ingestion-restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let execution = value(&authority.snapshot().unwrap()).unwrap();
    for _ in 0..40 {
        let view = f.service().reconcile(&session, &request).unwrap();
        if !view.has_more {
            assert_eq!(view.routed_updates, 4);
            assert_eq!(view.rejected_events, 0);
            assert_eq!(value(&authority.snapshot().unwrap()).unwrap(), execution);
            for position in &original.positions {
                let page = f
                    .service()
                    .recipient_page(
                        &session,
                        &RecipientInboxQuery {
                            recipient: position.recipient.clone(),
                            after: None,
                            limit: 16,
                        },
                    )
                    .unwrap();
                assert_eq!(page.queued_through, 4);
                assert_eq!(page.included_through, 0);
            }
            return;
        }
    }
    panic!("inbox ingestion failed to converge without creating source events");
}

// Bounded inert observation fixture. Production parser/managed-owner tests create
// genuine SessionInputRequest values; these tests isolate authenticated routing.
fn waiting_input_detail() -> Value {
    #[derive(serde::Serialize)]
    #[serde(rename_all = "camelCase")]
    struct Identity<'a> {
        request_id: &'a str,
        native_session_id: &'a str,
        native_turn_id: &'a str,
        item_id: &'a str,
    }
    let identity = Identity {
        request_id: "original-question",
        native_session_id: "synthetic-session",
        native_turn_id: "synthetic-turn",
        item_id: "question-item",
    };
    json!({"version":1,"sourceSequence":4,"requestDigest":"a".repeat(64),"identityDigest":digest(&identity).unwrap(),
        "identity":identity,"questionCount":1,"secretQuestionCount":0,"isBlocking":true,"autoResolutionMs":null,
        "content":"fullSafe","questions":[{"id":"direction","header":"Direction","question":"Which direction?",
            "isOther":true,"isSecret":false,"options":[{"label":"Inspect","description":"Review original evidence"}]}],
        "untrustedData":true,"responseAvailable":false,"answerSent":false})
}
fn append_waiting_input(f: &Fixture, detail: Value, stopped: bool) -> RouteTeamUpdateCommand {
    let prior = f.observations().pop().unwrap();
    let TeamUpdateSource::WorkerObservation {
        run_id,
        action_id,
        native_revision,
        ..
    } = prior.source
    else {
        panic!("worker source")
    };
    let key = format!("native.dispatch.v1.{run_id}.{action_id}");
    let mut record: NativeDispatchRecord =
        serde_json::from_value(f.store.load_projection(&key).unwrap().unwrap().value).unwrap();
    record.revision += 1;
    record.stop_requested = stopped;
    record.last_observation_digest =
        digest(&("workerInputAwaitingUser", &detail, &record)).unwrap();
    let command = format!(
        "native-observation.{}.{}",
        record.binding.dispatch_id, record.revision
    );
    f.store.commit(&key,native_revision,&command,&value(&record).unwrap(),&[NewEvent::new(f.team.project_id.to_string(),"nativeDispatchObserved",json!({
        "dispatchId":record.binding.dispatch_id,"runId":run_id,"actionId":action_id,"revision":record.revision,"kind":"workerInputAwaitingUser","evidenceKind":"observed","simulation":false,"payload":detail
    }))]).unwrap();
    let proof = f
        .store
        .load_command_evidence(&key, &command)
        .unwrap()
        .unwrap();
    RouteTeamUpdateCommand {
        team_id: f.team.team_id,
        expected_team_revision: f.team.revision,
        source: TeamUpdateSource::WorkerObservation {
            run_id,
            action_id,
            native_revision: record.revision,
            event_id: proof.events[0].id.parse().unwrap(),
            event_sequence: proof.events[0].sequence,
        },
    }
}
#[test]
fn original_waiting_user_input_routes_as_untrusted_observation_without_answer_authority() {
    let f = Fixture::new();
    let old = f.service().route(&f.session, &f.approval).unwrap();
    let source = append_waiting_input(&f, waiting_input_detail(), false);
    let before = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let result = f.service().route(&f.session, &source).unwrap();
    assert_eq!(
        result.update.source_detail_scope,
        InboxSourceDetailScope::AuthorAndParent
    );
    assert!(result.update.detail.contains("explicit User input"));
    assert!(result.update.detail.contains("cannot submit an answer"));
    assert!(!result.update.detail.contains("Stop was requested"));
    assert_eq!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap(),
        before
    );
    let duplicate = f.service().route(&f.session, &source).unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(result.update, duplicate.update);
    assert_eq!(result.positions, duplicate.positions);
    let historical = f.service().route(&f.session, &f.approval).unwrap();
    assert!(historical.duplicate);
    assert_eq!(old.update, historical.update);
    assert_eq!(old.positions, historical.positions);
}
#[test]
fn waiting_user_input_requires_safe_complete_original_content_and_nonstopped_source() {
    for variant in 0..4 {
        let f = Fixture::new();
        let mut detail = waiting_input_detail();
        match variant {
            0 => {}
            1 => {
                detail["content"] = json!("unavailableSize");
                detail["questions"] = Value::Null;
            }
            2 => {
                detail["questions"][0]["isSecret"] = json!(true);
                detail["secretQuestionCount"] = json!(1);
            }
            _ => {
                detail["answerSent"] = json!(true);
            }
        }
        let source = append_waiting_input(&f, detail, variant == 0);
        assert!(
            f.service().route(&f.session, &source).is_err(),
            "accepted malformed waiting source {variant}"
        );
    }
}

#[test]
fn legacy_route_retry_retains_unmapped_original_without_inventory_retrofit() {
    let f = Fixture::new();
    let execution = core(&f.store, &f.session).unwrap();
    let update = source_update(&f.store, &execution, &f.team, &f.approval.source).unwrap();
    let mut heads = Vec::new();
    let mut updates = Vec::new();
    for recipient in recipients(&f.team).unwrap() {
        let head = Head {
            revision: 1,
            recipient: recipient.clone(),
            queued_through: 1,
            included_through: 0,
            provider_accepted_through: 0,
            acknowledged_through: 0,
            last_update_id: update.update_id.clone(),
        };
        updates.push(ProjectionUpdate {
            key: head_key(&recipient).unwrap(),
            expected_revision: 0,
            value: value(&head).unwrap(),
        });
        updates.push(ProjectionUpdate {
            key: entry_key(&recipient, 1).unwrap(),
            expected_revision: 0,
            value: value(&RecipientInboxEntry {
                sequence: 1,
                recipient,
                update: update.clone(),
            })
            .unwrap(),
        });
        heads.push(head);
    }
    let record = RouteRecord {
        revision: 1,
        update,
        heads,
        core_instance: f.session.instance(),
        core_generation: f.session.generation(),
        team_revision: f.team.revision,
    };
    let key = route_key(&record.update.update_id);
    let command = route_command(&record.update.update_id);
    f.store
        .commit_with_updates(
            &key,
            0,
            &command,
            &value(&record).unwrap(),
            &[NewEvent::new(
                f.team.project_id.to_string(),
                "teamInboxUpdateRouted",
                value(&record).unwrap(),
            )],
            &updates,
            &[
                ProjectionGuard {
                    key: plans::projection_key(f.team.team_id),
                    expected_revision: f.team.revision,
                },
                ProjectionGuard {
                    key: crate::execution::KEY.into(),
                    expected_revision: execution.revision,
                },
            ],
        )
        .unwrap();
    let before = f
        .store
        .project_deletion_inventory(&f.team.project_id.to_string())
        .unwrap();
    assert!(before.records.iter().any(|entry| entry.kind
        == codeswitch_storage::InventoryRecordKind::Command
        && entry.id == command
        && entry.disposition == codeswitch_storage::InventoryDisposition::Unmapped));
    let original = f
        .store
        .load_command_evidence(&key, &command)
        .unwrap()
        .unwrap();
    assert!(matches!(
        f.store.projection_revision_with_ownership(&key),
        Err(codeswitch_storage::Error::IntegrityFailed)
    ));
    let heads = updates
        .iter()
        .map(|update| {
            let projection = f.store.load_projection(&update.key).unwrap().unwrap();
            (projection.revision, projection.value)
        })
        .collect::<Vec<_>>();
    let retry = f.service().route(&f.session, &f.approval).unwrap();
    for (update, original_head) in updates.iter().zip(heads) {
        let actual = f.store.load_projection(&update.key).unwrap().unwrap();
        assert_eq!((actual.revision, actual.value), original_head);
    }
    assert!(retry.duplicate);
    assert_eq!(retry.update, record.update);
    assert!(retry
        .positions
        .iter()
        .all(|position| position.sequence == 1));
    assert_eq!(
        f.store
            .load_command_evidence(&key, &command)
            .unwrap()
            .unwrap(),
        original
    );
    assert_eq!(
        f.store
            .project_deletion_inventory(&f.team.project_id.to_string())
            .unwrap(),
        before
    );
}
