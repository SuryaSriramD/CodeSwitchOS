use super::*;
use crate::plans::{AssignmentProposal, PlanActor, PlanCommand, PlanOperation, TeamPlanSnapshot};
use crate::team_inbox::RecipientInboxQuery;
use codeswitch_providers::ProviderKind;
use codeswitch_storage::NewEvent;
use serde_json::json;

const KEY: [u8; 32] = [46; 32];
struct Fixture {
    dir: tempfile::TempDir,
    store: Store,
    core: CoreSession,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let store = Store::open(dir.path().join("pump.db"), &KEY).unwrap();
        let core = ExecutionAuthority::new(&store)
            .begin_core("core", 0)
            .unwrap()
            .session;
        Self { dir, store, core }
    }
    fn team(&self, number: u128, approved: bool) -> TeamPlanSnapshot {
        let id = Uuid::from_u128(number);
        let registry = PlanRegistry::new(&self.store);
        let apply = |revision, operation| {
            registry
                .execute(
                    &self.core,
                    &PlanCommand {
                        command_id: format!("plan-{id}-{revision}"),
                        expected_revision: revision,
                        team_id: id,
                        actor: PlanActor::User,
                        operation,
                    },
                )
                .unwrap()
                .snapshot
        };
        let registered = apply(
            0,
            PlanOperation::Register {
                project_id: Uuid::new_v4(),
                conversation_id: Uuid::new_v4(),
                supervisor_id: Uuid::new_v4(),
                supervisor_provider: ProviderKind::Codex,
                objective: "Observe saved work evidence".into(),
            },
        );
        if !approved {
            return registered;
        }
        let draft = apply(
            1,
            PlanOperation::Propose {
                expected_draft_revision: 0,
                assignments: vec![AssignmentProposal {
                    id: Uuid::new_v4(),
                    worker_id: Uuid::new_v4(),
                    provider: ProviderKind::Codex,
                    title: "Implement bounded work".into(),
                    scope: vec!["src/lib.rs".into()],
                    deliverables: vec!["Reviewed change".into()],
                    acceptance_checks: vec!["Project check".into()],
                    depends_on: vec![],
                }],
            },
        )
        .draft
        .unwrap();
        apply(
            2,
            PlanOperation::Approve {
                draft_revision: draft.revision,
                content_hash: draft.content_hash,
            },
        )
    }
    fn backlog(&self, team: &TeamPlanSnapshot, count: usize) {
        self.store
            .commit(
                &format!("fixture.{}", team.team_id),
                0,
                &format!("backlog-{}", team.team_id),
                &json!({}),
                &(0..count)
                    .map(|index| {
                        NewEvent::new(
                            team.project_id.to_string(),
                            "fixtureEvidence",
                            json!({"index":index}),
                        )
                    })
                    .collect::<Vec<_>>(),
            )
            .unwrap();
    }
    fn pump(&self, scan: &mut TeamInboxScan) -> TeamInboxPoll {
        TeamInboxPump::new(&self.store)
            .poll(&self.core, scan)
            .unwrap()
    }
    fn assert_one_queued_plan(&self, core: &CoreSession, team_id: Uuid) {
        let inbox = TeamInboxService::new(&self.store);
        for recipient in inbox.recipients(core, team_id).unwrap().recipients {
            let page = inbox
                .recipient_page(
                    core,
                    &RecipientInboxQuery {
                        recipient,
                        after: None,
                        limit: 16,
                    },
                )
                .unwrap();
            assert_eq!(page.entries.len(), 1);
            assert_eq!(page.queued_through, 1);
            assert_eq!(page.included_through, 0);
            assert_eq!(page.provider_accepted_through, 0);
            assert_eq!(page.acknowledged_through, 0);
        }
    }
}

#[test]
fn approved_saved_teams_are_ingested_without_selected_project_or_dispatch() {
    let f = Fixture::new();
    let first = f.team(10, true);
    let second = f.team(20, true);
    f.team(30, false);
    let stopped = f.team(40, true);
    let stopped = PlanRegistry::new(&f.store)
        .execute(
            &f.core,
            &PlanCommand {
                command_id: "stop-team".into(),
                expected_revision: stopped.revision,
                team_id: stopped.team_id,
                actor: PlanActor::User,
                operation: PlanOperation::Stop,
            },
        )
        .unwrap()
        .snapshot;
    let execution = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let view = f.pump(&mut TeamInboxScan::default());
    assert_eq!(view.scanned_keys, 4);
    assert_eq!(view.eligible_teams, 2);
    assert_eq!(view.checkpoints.len(), 2);
    assert!(view.issues.is_empty() && view.completed_pass && !view.execution_available);
    f.assert_one_queued_plan(&f.core, first.team_id);
    f.assert_one_queued_plan(&f.core, second.team_id);
    assert_eq!(
        TeamInboxService::new(&f.store)
            .context_ingestion(&stopped)
            .unwrap()
            .revision,
        0
    );
    assert_eq!(
        ExecutionAuthority::new(&f.store)
            .snapshot()
            .unwrap()
            .revision,
        execution.revision
    );
    assert!(ExecutionAuthority::new(&f.store)
        .snapshot()
        .unwrap()
        .runs
        .is_empty());
}

#[test]
fn fair_bounded_discovery_wraps_and_finds_new_keys_on_both_sides() {
    let f = Fixture::new();
    for id in [10, 20, 30, 40, 50, 60] {
        f.team(id, true);
    }
    let mut scan = TeamInboxScan::default();
    let first = f.pump(&mut scan);
    assert_eq!(first.scanned_keys, MAX_TEAMS_PER_POLL);
    assert!(first.discovery_has_more);
    f.team(5, true);
    f.team(100, true);
    let second = f.pump(&mut scan);
    assert_eq!(
        second
            .checkpoints
            .iter()
            .map(|v| v.team_id.as_u128())
            .collect::<Vec<_>>(),
        [50, 60]
    );
    assert!(second.completed_pass);
    let third = f.pump(&mut scan);
    let fourth = f.pump(&mut scan);
    assert_eq!(third.pass, 2);
    let seen = third
        .checkpoints
        .iter()
        .chain(&fourth.checkpoints)
        .map(|v| v.team_id.as_u128())
        .collect::<Vec<_>>();
    assert_eq!(seen, [5, 10, 20, 30, 40, 50, 60, 100]);
}

#[test]
fn each_poll_has_fixed_team_and_event_budgets_even_with_large_backlogs() {
    let f = Fixture::new();
    for id in 1..=5 {
        let team = f.team(id, true);
        f.backlog(&team, 50);
    }
    let mut scan = TeamInboxScan::default();
    let first = f.pump(&mut scan);
    assert_eq!(first.checkpoints.len(), 4);
    assert!(first
        .checkpoints
        .iter()
        .all(|v| v.inspected_events == MAX_EVENTS_PER_TEAM as u64 && v.has_more));
    let second = f.pump(&mut scan);
    assert_eq!(second.checkpoints.len(), 1);
    assert!(second.completed_pass && second.checkpoints[0].has_more);
}

#[test]
fn malformed_keys_and_records_never_starve_later_registered_teams() {
    let f = Fixture::new();
    for key in [
        "plans.team.v1.0000".into(),
        plans::projection_key(Uuid::from_u128(2)),
    ] {
        f.store
            .commit(
                &key,
                0,
                &format!("bad-{key}"),
                &json!({"snapshot":"bad"}),
                &[],
            )
            .unwrap();
    }
    let team = f.team(3, true);
    let view = f.pump(&mut TeamInboxScan::default());
    assert_eq!(view.issues.len(), 2);
    assert!(view
        .issues
        .iter()
        .any(|issue| issue.code == TeamInboxPumpIssueCode::InvalidTeamKey));
    assert!(view
        .issues
        .iter()
        .any(|issue| issue.code == TeamInboxPumpIssueCode::TeamUnavailable));
    assert_eq!(view.checkpoints[0].team_id, team.team_id);
    f.assert_one_queued_plan(&f.core, team.team_id);
}

#[test]
fn restart_resumes_durable_source_cursor_and_does_not_duplicate_routes() {
    let f = Fixture::new();
    let team = f.team(10, true);
    f.backlog(&team, 50);
    let before = f.pump(&mut TeamInboxScan::default()).checkpoints.remove(0);
    let reopened = Store::open(f.dir.path().join("pump.db"), &KEY).unwrap();
    let authority = ExecutionAuthority::new(&reopened);
    let next = authority
        .begin_core("restart", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    let after = TeamInboxPump::new(&reopened)
        .poll(&next, &mut TeamInboxScan::default())
        .unwrap()
        .checkpoints
        .remove(0);
    assert!(after.source_cursor > before.source_cursor);
    assert_eq!(after.inspected_events - before.inspected_events, 16);
    assert_eq!(after.routed_updates, before.routed_updates);
    f.assert_one_queued_plan(&next, team.team_id);
}

#[test]
fn idle_polls_create_no_checkpoints_or_events_and_stale_cores_stop() {
    let f = Fixture::new();
    let empty = f.pump(&mut TeamInboxScan::default());
    assert_eq!(empty.scanned_keys, 0);
    assert!(f
        .store
        .projection_keys_page("team.inbox.", None, None, 128)
        .unwrap()
        .keys
        .is_empty());
    let team = f.team(10, true);
    let mut scan = TeamInboxScan::default();
    f.pump(&mut scan);
    let before = f.pump(&mut scan).checkpoints.remove(0);
    assert!(!before.has_more);
    let events = f
        .store
        .replay(&team.project_id.to_string(), 0, 128)
        .unwrap();
    let trigger_commands = f
        .store
        .command_ids_with_prefix("trigger-pump-", 128)
        .unwrap();
    assert_eq!(trigger_commands.len(), 1);
    let recipient = supervisor(&f.store, &f.core, team.team_id);
    let trigger_progress = SupervisorTriggerService::new(&f.store)
        .progress(&recipient)
        .unwrap();
    for _ in 0..3 {
        let after = f.pump(&mut scan);
        assert_eq!(after.checkpoints[0], before);
        assert_eq!(after.trigger_scans[0].progress, trigger_progress);
        assert!(after.trigger_scans[0].created_trigger_id.is_none());
    }
    assert_eq!(
        f.store
            .command_ids_with_prefix("trigger-pump-", 128)
            .unwrap(),
        trigger_commands
    );
    assert_eq!(
        f.store
            .replay(&team.project_id.to_string(), 0, 128)
            .unwrap()
            .len(),
        events.len()
    );
    let authority = ExecutionAuthority::new(&f.store);
    let next = authority
        .begin_core("new-core", authority.snapshot().unwrap().revision)
        .unwrap()
        .session;
    assert!(matches!(
        TeamInboxPump::new(&f.store).poll(&f.core, &mut scan),
        Err(TeamInboxPumpError::Fenced)
    ));
    assert!(matches!(
        TeamInboxPump::new(&f.store).poll(&next, &mut scan),
        Err(TeamInboxPumpError::Fenced)
    ));
    let fresh = TeamInboxPump::new(&f.store)
        .poll(&next, &mut TeamInboxScan::default())
        .unwrap();
    assert_eq!(fresh.checkpoints[0], before);
}

#[test]
fn competing_background_and_manual_readers_keep_one_route_and_delivery_unchanged() {
    let f = Fixture::new();
    let team = f.team(10, true);
    let barrier = std::sync::Arc::new(std::sync::Barrier::new(2));
    let jobs: Vec<_> = (0..2)
        .map(|_| {
            let path = f.dir.path().join("pump.db");
            let session = f.core.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let store = Store::open(path, &KEY).unwrap();
                barrier.wait();
                TeamInboxPump::new(&store)
                    .poll(&session, &mut TeamInboxScan::default())
                    .unwrap()
            })
        })
        .collect();
    for job in jobs {
        job.join().unwrap();
    }
    f.pump(&mut TeamInboxScan::default());
    f.assert_one_queued_plan(&f.core, team.team_id);
}

#[test]
fn failed_ingestion_checkpoint_is_retained_and_does_not_block_other_teams() {
    let f = Fixture::new();
    let broken = f.team(10, true);
    let healthy = f.team(20, true);
    f.pump(&mut TeamInboxScan::default());
    let key = format!("team.inbox.ingestion.v1.{}", broken.team_id);
    let prior = f.store.load_projection(&key).unwrap().unwrap();
    f.store
        .commit(
            &key,
            prior.revision,
            "corrupt-checkpoint",
            &json!({"invalid":true}),
            &[],
        )
        .unwrap();
    let corrupted = f.store.load_projection(&key).unwrap().unwrap();
    f.backlog(&healthy, 3);
    let mut scan = TeamInboxScan::default();
    for _ in 0..2 {
        let view = f.pump(&mut scan);
        assert_eq!(view.issues.len(), 1);
        assert_eq!(view.issues[0].team_id, Some(broken.team_id));
        assert_eq!(
            view.issues[0].code,
            TeamInboxPumpIssueCode::IngestionUnavailable
        );
        assert_eq!(view.checkpoints.len(), 1);
        assert_eq!(view.checkpoints[0].team_id, healthy.team_id);
        assert!(!view.checkpoints[0].has_more);
        assert_eq!(f.store.load_projection(&key).unwrap().unwrap(), corrupted);
    }
    f.assert_one_queued_plan(&f.core, healthy.team_id);
}

// New trigger-caller fixtures use real encrypted receipts with explicitly synthetic
// negative native observations. They launch no process and manufacture no positive
// provider acceptance, check success, or quiescence evidence.
use crate::supervisor_instructions::tests::Fixture as ReviewFixture;
use codeswitch_providers::ChargeExposure;

struct HookReset;
impl HookReset {
    fn install(hook: impl FnMut(&str, &Store) -> crate::Result<()> + 'static) -> Self {
        FIXTURE_HOOK.with(|slot| {
            assert!(slot.borrow().is_none());
            *slot.borrow_mut() = Some(Box::new(hook));
        });
        Self
    }
}
impl Drop for HookReset {
    fn drop(&mut self) {
        FIXTURE_HOOK.with(|slot| slot.borrow_mut().take());
    }
}
fn supervisor(store: &Store, session: &CoreSession, team: Uuid) -> InboxRecipient {
    TeamInboxService::new(store)
        .recipients(session, team)
        .unwrap()
        .recipients
        .into_iter()
        .find(|r| r.role == InboxRole::Supervisor)
        .unwrap()
}
fn source_events(kinds: &[&str]) -> (ReviewFixture, Vec<codeswitch_storage::CommandEvidence>) {
    use crate::{execution::ExecutionOperation, native_dispatch::NativeDispatchRecord};
    use codeswitch_runner::{RunnerBinding, RunnerScope};
    let f = ReviewFixture::new(ChargeExposure::SubscriptionOnly, 4);
    f.approved();
    let worker = f.worker(0);
    let run = worker.subject.run_id();
    let action = worker.subject.action_id();
    let dispatch = Uuid::new_v4();
    f.execution(ExecutionOperation::MarkDispatched {
        run_id: run,
        writer_generation: worker.subject.generation(),
        action_id: action,
        dispatch_id: dispatch,
    });
    let mut previous = String::new();
    let mut sources = Vec::new();
    for (offset, kind) in kinds.iter().enumerate() {
        let revision = offset as u64 + 1;
        let detail = json!({"diagnostic":"PRIVATE-SYNTHETIC-NEGATIVE-OBSERVATION"});
        let mut record = NativeDispatchRecord {
            revision,
            last_observation_digest: previous.clone(),
            project_id: f.project.to_string(),
            binding: RunnerBinding {
                core_instance: f.session.instance(),
                core_generation: f.session.generation(),
                run_id: run,
                action_id: action,
                dispatch_id: dispatch,
                runner_instance: worker.runner,
                scope: RunnerScope::ProjectWriter {
                    generation: worker.subject.generation(),
                },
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
        record.last_observation_digest = format!(
            "{:x}",
            Sha256::digest(serde_json::to_vec(&(kind, &detail, &record)).unwrap())
        );
        previous = record.last_observation_digest.clone();
        let key = format!("native.dispatch.v1.{run}.{action}");
        let command = format!("native-observation.{dispatch}.{revision}");
        f.store.commit(&key, revision-1, &command, &serde_json::to_value(&record).unwrap(), &[NewEvent::new(
            f.project.to_string(), "nativeDispatchObserved",
            json!({"runId":run,"actionId":action,"dispatchId":dispatch,"revision":revision,"kind":kind,"evidenceKind":"observed","simulation":false,"payload":detail}),
        )]).unwrap();
        sources.push(
            f.store
                .load_command_evidence(&key, &command)
                .unwrap()
                .unwrap(),
        );
    }
    // Deliberately do not call route/reconcile: the real pump must ingest these.
    (f, sources)
}
fn ingest_sources(f: &ReviewFixture) {
    for _ in 0..64 {
        let page = TeamInboxService::new(&f.store)
            .reconcile(
                &f.session,
                &ReconcileTeamInboxRequest {
                    team_id: f.team,
                    max_events: 16,
                },
            )
            .unwrap();
        if !page.has_more {
            return;
        }
    }
    panic!("fixture failed to finish bounded ingestion");
}
fn drain_pump(f: &ReviewFixture) -> TeamInboxPoll {
    let mut scan = TeamInboxScan::default();
    for _ in 0..64 {
        let page = TeamInboxPump::new(&f.store)
            .poll(&f.session, &mut scan)
            .unwrap();
        assert!(page.issues.is_empty(), "{page:?}");
        if page.completed_pass
            && page.checkpoints.iter().all(|c| !c.has_more)
            && page.trigger_scans.iter().all(|c| !c.progress.has_more)
        {
            return page;
        }
    }
    panic!("fixture failed to finish bounded trigger scan");
}
fn trigger_events(store: &Store, project: Uuid) -> Vec<serde_json::Value> {
    store
        .replay(&project.to_string(), 0, 1000)
        .unwrap()
        .into_iter()
        .filter(|event| event.kind == "supervisorTriggerCoalesced")
        .map(|event| event.payload)
        .collect()
}

#[test]
fn native_sources_flow_through_real_ingestion_to_ordered_exact_triggers_without_inference() {
    let (f, sources) = source_events(&["processStarted", "requestFailed", "approvalBlocked"]);
    let r = supervisor(&f.store, &f.session, f.team);
    let before_execution = ExecutionAuthority::new(&f.store).snapshot().unwrap();
    let before_admission = serde_json::to_value(f.admission().snapshot().unwrap()).unwrap();
    assert!(trigger_events(&f.store, f.project).is_empty());
    let result = drain_pump(&f);
    assert_eq!(result.trigger_scans.len(), 1);
    assert!(result.trigger_scans[0].progress.trigger_count > 0);
    let page = SupervisorTriggerService::new(&f.store)
        .list(&r, 0, 16)
        .unwrap();
    let evidence: Vec<_> = page
        .entries
        .iter()
        .flat_map(|v| &v.trigger.evidence)
        .collect();
    assert_eq!(evidence.len(), 2);
    assert!(evidence[0].sequence < evidence[1].sequence);
    for (actual, original) in evidence.iter().zip(&sources[1..]) {
        let event = &original.events[0];
        assert_eq!(actual.source.event_id.to_string(), event.id);
        assert_eq!(actual.source.event_sequence, event.sequence);
        let entry = TeamInboxService::new(&f.store)
            .context_entry(&r, actual.sequence)
            .unwrap();
        assert_eq!(actual.source, entry.update.source);
        assert_eq!(actual.update_id, entry.update.update_id);
    }
    assert!(!serde_json::to_string(&result)
        .unwrap()
        .contains("PRIVATE-SYNTHETIC"));
    assert!(
        !result.execution_available && result.trigger_scans.iter().all(|s| !s.execution_available)
    );
    assert_eq!(
        ExecutionAuthority::new(&f.store).snapshot().unwrap(),
        before_execution
    );
    assert_eq!(
        serde_json::to_value(f.admission().snapshot().unwrap()).unwrap(),
        before_admission
    );
    let delivery = crate::team_context::delivery_progress(&f.store, &r).unwrap();
    assert_eq!(delivery.included_through, 0);
    assert_eq!(delivery.provider_accepted_through, 0);
    assert_eq!(delivery.acknowledged_through, 0);
    let recorded = trigger_events(&f.store, f.project);
    drain_pump(&f);
    assert_eq!(trigger_events(&f.store, f.project), recorded);
}

#[test]
fn trigger_scan_has_its_own_sixteen_entry_budget_and_retains_pending_classification() {
    let (f, _) = source_events(&["requestFailed"; 40]);
    ingest_sources(&f);
    let mut scan = TeamInboxScan::default();
    let first = TeamInboxPump::new(&f.store)
        .poll(&f.session, &mut scan)
        .unwrap();
    assert!(!first.checkpoints[0].has_more);
    assert_eq!(first.trigger_scans[0].progress.scanned_through, 16);
    assert!(first.trigger_scans[0].progress.has_more);
    let second = TeamInboxPump::new(&f.store)
        .poll(&f.session, &mut scan)
        .unwrap();
    assert_eq!(second.trigger_scans[0].progress.scanned_through, 32);
    let last = drain_pump(&f);
    assert_eq!(last.trigger_scans[0].progress.scanned_through, 41);
    assert!(!last.trigger_scans[0].progress.has_more);
    let r = supervisor(&f.store, &f.session, f.team);
    let page = SupervisorTriggerService::new(&f.store)
        .list(&r, 0, 16)
        .unwrap();
    assert_eq!(
        page.entries
            .iter()
            .map(|v| v.trigger.evidence.len())
            .sum::<usize>(),
        40
    );
    assert_eq!(page.entries.len(), 3);
}

#[test]
fn committed_trigger_lost_reply_is_recovered_without_duplicate_membership() {
    let (f, _) = source_events(&["requestFailed", "approvalBlocked"]);
    ingest_sources(&f);
    let hook = HookReset::install(|phase, _| {
        if phase == "after-trigger" {
            Err(crate::Error::Persistence("synthetic lost reply".into()))
        } else {
            Ok(())
        }
    });
    let first = TeamInboxPump::new(&f.store)
        .poll(&f.session, &mut TeamInboxScan::default())
        .unwrap();
    assert!(first.trigger_scans.is_empty());
    assert_eq!(
        first.issues[0].code,
        TeamInboxPumpIssueCode::TriggerScanUnavailable
    );
    let saved = trigger_events(&f.store, f.project);
    assert_eq!(saved.len(), 1);
    drop(hook);
    let repeated = drain_pump(&f);
    assert_eq!(repeated.trigger_scans[0].progress.trigger_count, 1);
    assert_eq!(trigger_events(&f.store, f.project), saved);
}

#[test]
fn real_encrypted_reopen_and_new_core_resume_original_trigger_cursor_without_replay() {
    let (f, _) = source_events(&["requestFailed"; 25]);
    ingest_sources(&f);
    let mut old_scan = TeamInboxScan::default();
    let first = TeamInboxPump::new(&f.store)
        .poll(&f.session, &mut old_scan)
        .unwrap();
    let previous = trigger_events(&f.store, f.project);
    let project = f.project;
    let team = f.team;
    let path = f.path();
    let ReviewFixture {
        directory,
        store: original,
        ..
    } = f;
    drop(original);
    let store = Store::open(path, &[97; 32]).unwrap();
    let execution = ExecutionAuthority::new(&store);
    let session = execution
        .begin_core(
            "restart-trigger-pump",
            execution.snapshot().unwrap().revision,
        )
        .unwrap()
        .session;
    assert_eq!(
        TeamInboxPump::new(&store)
            .poll(&session, &mut old_scan)
            .unwrap_err(),
        TeamInboxPumpError::Fenced
    );
    let result = TeamInboxPump::new(&store)
        .poll(&session, &mut TeamInboxScan::default())
        .unwrap();
    assert!(result.issues.is_empty());
    assert_eq!(result.trigger_scans[0].progress.scanned_through, 26);
    assert!(result.trigger_scans[0].progress.revision > first.trigger_scans[0].progress.revision);
    let events = trigger_events(&store, project);
    assert_eq!(events.len(), 2);
    assert_eq!(events[0], previous[0]);
    let r = supervisor(&store, &session, team);
    let page = SupervisorTriggerService::new(&store)
        .list(&r, 0, 16)
        .unwrap();
    let sequences: std::collections::BTreeSet<_> = page
        .entries
        .iter()
        .flat_map(|e| e.trigger.evidence.iter().map(|e| e.sequence))
        .collect();
    assert_eq!(sequences, (2..=26).collect());
    assert!(execution.snapshot().unwrap().supervisor_runs.is_empty());
    drop(store);
    drop(directory);
}

#[test]
fn revoked_team_between_ingestion_and_trigger_derivation_creates_no_stale_trigger() {
    let (f, _) = source_events(&["requestFailed"]);
    ingest_sources(&f);
    let session = f.session.clone();
    let team = f.team;
    let hook = HookReset::install(move |phase, store| {
        if phase == "after-ingestion" {
            let registry = PlanRegistry::new(store);
            let current = registry.snapshot(team)?.unwrap();
            registry.execute(
                &session,
                &PlanCommand {
                    command_id: "stop-between-pump-stages".into(),
                    expected_revision: current.revision,
                    team_id: team,
                    actor: PlanActor::User,
                    operation: PlanOperation::Stop,
                },
            )?;
        }
        Ok(())
    });
    let result = TeamInboxPump::new(&f.store)
        .poll(&f.session, &mut TeamInboxScan::default())
        .unwrap();
    assert_eq!(result.checkpoints.len(), 1);
    assert!(result.trigger_scans.is_empty());
    assert_eq!(
        result.issues[0].code,
        TeamInboxPumpIssueCode::TriggerScanUnavailable
    );
    assert!(trigger_events(&f.store, f.project).is_empty());
    drop(hook);
    assert_eq!(
        TeamInboxPump::new(&f.store)
            .poll(&f.session, &mut TeamInboxScan::default())
            .unwrap()
            .eligible_teams,
        0
    );
}

#[test]
fn changed_supervisor_at_commit_boundary_cannot_populate_old_recipient() {
    let (f, _) = source_events(&["requestFailed"]);
    ingest_sources(&f);
    let old = supervisor(&f.store, &f.session, f.team);
    let session = f.session.clone();
    let team = f.team;
    let hook = HookReset::install(move |phase, store| {
        if phase == "before-trigger" {
            let registry = PlanRegistry::new(store);
            let current = registry.snapshot(team)?.unwrap();
            registry.execute(
                &session,
                &PlanCommand {
                    command_id: "replace-between-pump-stages".into(),
                    expected_revision: current.revision,
                    team_id: team,
                    actor: PlanActor::User,
                    operation: PlanOperation::ReplaceSupervisor {
                        supervisor_id: Uuid::new_v4(),
                        provider: ProviderKind::Codex,
                    },
                },
            )?;
        }
        Ok(())
    });
    let result = TeamInboxPump::new(&f.store)
        .poll(&f.session, &mut TeamInboxScan::default())
        .unwrap();
    assert!(result.trigger_scans.is_empty());
    assert_eq!(
        result.issues[0].code,
        TeamInboxPumpIssueCode::TriggerScanUnavailable
    );
    assert_eq!(
        SupervisorTriggerService::new(&f.store)
            .progress(&old)
            .unwrap()
            .trigger_count,
        0
    );
    drop(hook);
}

#[test]
fn changed_binding_after_committed_trigger_omits_stale_status_but_preserves_history() {
    let (f, _) = source_events(&["requestFailed"]);
    ingest_sources(&f);
    let session = f.session.clone();
    let team = f.team;
    let hook = HookReset::install(move |phase, store| {
        if phase == "after-trigger" {
            let registry = PlanRegistry::new(store);
            let current = registry.snapshot(team)?.unwrap();
            registry.execute(
                &session,
                &PlanCommand {
                    command_id: "stop-after-trigger-commit".into(),
                    expected_revision: current.revision,
                    team_id: team,
                    actor: PlanActor::User,
                    operation: PlanOperation::Stop,
                },
            )?;
        }
        Ok(())
    });
    let result = TeamInboxPump::new(&f.store)
        .poll(&f.session, &mut TeamInboxScan::default())
        .unwrap();
    assert!(result.trigger_scans.is_empty());
    assert_eq!(
        result.issues[0].code,
        TeamInboxPumpIssueCode::TriggerScanUnavailable
    );
    assert_eq!(trigger_events(&f.store, f.project).len(), 1);
    drop(hook);
}

#[test]
fn trigger_source_failure_is_separate_from_ingestion_and_does_not_starve_later_team() {
    let f = Fixture::new();
    let broken = f.team(10, true);
    let healthy = f.team(20, true);
    f.pump(&mut TeamInboxScan::default());
    let r = supervisor(&f.store, &f.core, broken.team_id);
    let key = format!(
        "supervisor.trigger.scan.v1:{:x}",
        Sha256::digest(serde_json::to_vec(&r).unwrap())
    );
    let old = f.store.load_projection(&key).unwrap().unwrap();
    f.store
        .commit(
            &key,
            old.revision,
            "corrupt-trigger-head",
            &json!({"invalid":true}),
            &[],
        )
        .unwrap();
    let result = f.pump(&mut TeamInboxScan::default());
    assert_eq!(result.checkpoints.len(), 2);
    assert_eq!(result.trigger_scans.len(), 1);
    assert_eq!(result.trigger_scans[0].team_id, healthy.team_id);
    assert_eq!(result.issues.len(), 1);
    assert_eq!(
        result.issues[0].code,
        TeamInboxPumpIssueCode::TriggerScanUnavailable
    );
    assert_eq!(result.issues[0].team_id, Some(broken.team_id));
}

#[test]
fn concurrent_pump_requests_have_deterministic_identity_and_one_exact_trigger() {
    let (f, _) = source_events(&["requestFailed", "approvalBlocked"]);
    ingest_sources(&f);
    let barrier = std::sync::Arc::new((std::sync::Mutex::new(0usize), std::sync::Condvar::new()));
    let jobs: Vec<_> = (0..2)
        .map(|_| {
            let path = f.path();
            let session = f.session.clone();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                let store = Store::open(path, &[97; 32]).unwrap();
                let _hook = HookReset::install(move |phase, _| {
                    if phase == "before-trigger" {
                        let (lock, wake) = &*barrier;
                        let mut arrived = lock.lock().unwrap();
                        *arrived += 1;
                        wake.notify_all();
                        let (arrived, _) = wake
                            .wait_timeout_while(arrived, std::time::Duration::from_secs(5), |n| {
                                *n < 2
                            })
                            .unwrap();
                        assert_eq!(*arrived, 2, "both exact requests must reach coalesce");
                    }
                    Ok(())
                });
                TeamInboxPump::new(&store)
                    .poll(&session, &mut TeamInboxScan::default())
                    .unwrap()
            })
        })
        .collect();
    let views: Vec<_> = jobs.into_iter().map(|j| j.join().unwrap()).collect();
    assert!(views.iter().all(|v| v.issues.is_empty()));
    assert_eq!(
        views[0].trigger_scans[0].created_trigger_id,
        views[1].trigger_scans[0].created_trigger_id
    );
    assert_eq!(trigger_events(&f.store, f.project).len(), 1);
    let r = supervisor(&f.store, &f.session, f.team);
    let progress = SupervisorTriggerService::new(&f.store)
        .progress(&r)
        .unwrap();
    assert_eq!(progress.revision, 1);
    assert_eq!(progress.trigger_count, 1);
}
