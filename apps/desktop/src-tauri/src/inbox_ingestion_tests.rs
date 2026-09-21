use super::*;
use codeswitch_orchestrator::team_inbox_pump::{TeamInboxPumpIssue, TeamInboxPumpIssueCode};
use fs2::FileExt;
use std::sync::{
    atomic::{AtomicUsize, Ordering},
    mpsc,
};
use std::time::Instant;
use uuid::Uuid;

type Poll = dyn Fn(&mut TeamInboxScan) -> Result<TeamInboxPoll, TeamInboxPumpError> + Send;
struct FixtureBackend {
    poll: Box<Poll>,
    lock: Option<std::fs::File>,
    ended: Option<mpsc::Sender<()>>,
}
impl Backend for FixtureBackend {
    fn poll(&self, scan: &mut TeamInboxScan) -> Result<TeamInboxPoll, TeamInboxPumpError> {
        (self.poll)(scan)
    }
}
impl Drop for FixtureBackend {
    fn drop(&mut self) {
        drop(self.lock.take());
        if let Some(ended) = self.ended.take() {
            let _ = ended.send(());
        }
    }
}
fn batch(pass: u64, more: bool) -> TeamInboxPoll {
    TeamInboxPoll {
        core_instance: Uuid::from_u128(1),
        core_generation: 1,
        pass,
        scanned_keys: if more { 4 } else { 2 },
        eligible_teams: 2,
        checkpoints: vec![],
        trigger_scans: vec![],
        issues: vec![],
        discovery_has_more: more,
        completed_pass: !more,
        check_discovery: codeswitch_orchestrator::team_inbox_pump::CheckInboxDiscovery {
            pass: 1,
            scanned_keys: 0,
            completed_pass: true,
            has_more: false,
            disposition: None,
            issue: None,
        },
        execution_available: false,
    }
}
fn await_status(
    job: &InboxIngestion,
    ready: impl Fn(&InboxIngestionStatus) -> bool,
) -> InboxIngestionStatus {
    let end = Instant::now() + Duration::from_secs(5);
    loop {
        let status = job.status().unwrap();
        if ready(&status) {
            return status;
        }
        assert!(
            Instant::now() < end,
            "background owner did not reach expected state: {status:?}"
        );
        std::thread::yield_now();
    }
}

#[test]
fn blocked_batch_keeps_status_responsive_and_lock_until_drop_stop_finishes() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("application.lock");
    let lock = std::fs::File::create(&path).unwrap();
    lock.try_lock_exclusive().unwrap();
    let contender = std::fs::File::open(&path).unwrap();
    let (entered, enter) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (ended, end) = mpsc::channel();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let job = InboxIngestion::new();
    let owner = job
        .start_backend(FixtureBackend {
            lock: Some(lock),
            ended: Some(ended),
            poll: Box::new(move |_| {
                count.fetch_add(1, Ordering::SeqCst);
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(batch(1, false))
            }),
        })
        .unwrap();
    enter.recv_timeout(Duration::from_secs(2)).unwrap();
    let cloned = job.clone();
    let (status_sent, status_received) = mpsc::channel();
    std::thread::spawn(move || status_sent.send(cloned.status()).unwrap());
    assert_eq!(
        status_received
            .recv_timeout(Duration::from_secs(1))
            .unwrap()
            .unwrap()
            .phase,
        InboxIngestionPhase::Running
    );
    let (dropped, drop_done) = mpsc::channel();
    std::thread::spawn(move || {
        drop(owner);
        dropped.send(()).unwrap();
    });
    drop_done.recv_timeout(Duration::from_secs(1)).unwrap();
    assert!(contender.try_lock_exclusive().is_err());
    release.send(()).unwrap();
    end.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(contender.try_lock_exclusive().is_ok());
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert_eq!(job.status().unwrap().phase, InboxIngestionPhase::Stopped);
    assert!(job.status().unwrap().last_batch.is_none());
}

#[test]
fn coverage_remembers_earlier_page_errors_without_claiming_global_sync() {
    let job = InboxIngestion::new();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let (ended, end) = mpsc::channel();
    let owner = job
        .start_backend(FixtureBackend {
            lock: None,
            ended: Some(ended),
            poll: Box::new(move |_| {
                let call = calls.fetch_add(1, Ordering::SeqCst);
                let mut view = batch(1, call == 0);
                if call == 0 {
                    view.issues.push(TeamInboxPumpIssue {
                        team_id: Some(Uuid::from_u128(3)),
                        code: TeamInboxPumpIssueCode::IngestionUnavailable,
                    });
                }
                Ok(view)
            }),
        })
        .unwrap();
    let status = await_status(&job, |state| {
        state.coverage.as_ref().is_some_and(|c| c.complete)
    });
    assert_eq!(status.phase, InboxIngestionPhase::Partial);
    let coverage = status.coverage.unwrap();
    assert_eq!(coverage.scanned_keys, 6);
    assert_eq!(coverage.failed_teams, 1);
    assert!(status.last_batch.unwrap().issues.is_empty());
    drop(owner);
    end.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 2);
}

#[test]
fn fenced_owner_stops_and_never_polls_again() {
    let job = InboxIngestion::new();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let (ended, end) = mpsc::channel();
    let owner = job
        .start_backend(FixtureBackend {
            lock: None,
            ended: Some(ended),
            poll: Box::new(move |_| {
                calls.fetch_add(1, Ordering::SeqCst);
                Err(TeamInboxPumpError::Fenced)
            }),
        })
        .unwrap();
    end.recv_timeout(Duration::from_secs(2)).unwrap();
    let status = job.status().unwrap();
    assert_eq!(status.phase, InboxIngestionPhase::Stopped);
    assert_eq!(status.error, Some(InboxIngestionError::OwnerFenced));
    assert_eq!(count.load(Ordering::SeqCst), 1);
    drop(owner);
}

#[test]
fn operational_failure_keeps_prior_coverage_and_retries_without_new_owner() {
    let job = InboxIngestion::new();
    let count = Arc::new(AtomicUsize::new(0));
    let calls = count.clone();
    let (ended, end) = mpsc::channel();
    let owner = job
        .start_backend(FixtureBackend {
            lock: None,
            ended: Some(ended),
            poll: Box::new(move |_| match calls.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(batch(1, true)),
                1 => Err(TeamInboxPumpError::Unavailable),
                _ => Ok(batch(1, false)),
            }),
        })
        .unwrap();
    let retrying = await_status(&job, |state| state.phase == InboxIngestionPhase::Retrying);
    assert_eq!(
        retrying.error,
        Some(InboxIngestionError::StorageUnavailable)
    );
    assert_eq!(retrying.coverage.unwrap().scanned_keys, 4);
    let recovered = await_status(&job, |state| state.phase == InboxIngestionPhase::Waiting);
    assert!(recovered.error.is_none());
    assert_eq!(recovered.coverage.unwrap().scanned_keys, 6);
    drop(owner);
    end.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(count.load(Ordering::SeqCst), 3);
}

#[test]
fn duplicate_start_and_shutdown_before_start_never_create_another_owner() {
    let job = InboxIngestion::new();
    job.stop();
    assert!(job
        .start_backend(FixtureBackend {
            lock: None,
            ended: None,
            poll: Box::new(|_| panic!("shutdown must prevent poll"))
        })
        .is_err());
    let running = InboxIngestion::new();
    let (entered, enter) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (ended, end) = mpsc::channel();
    let owner = running
        .start_backend(FixtureBackend {
            lock: None,
            ended: Some(ended),
            poll: Box::new(move |_| {
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(5)).unwrap();
                Ok(batch(1, false))
            }),
        })
        .unwrap();
    enter.recv_timeout(Duration::from_secs(2)).unwrap();
    assert!(running
        .start_backend(FixtureBackend {
            lock: None,
            ended: None,
            poll: Box::new(|_| panic!("duplicate owner"))
        })
        .is_err());
    drop(owner);
    release.send(()).unwrap();
    end.recv_timeout(Duration::from_secs(2)).unwrap();
}

fn trigger_batch(pass: u64, more: bool, team: u128, count: u64, backlog: bool) -> TeamInboxPoll {
    use codeswitch_orchestrator::{
        supervisor_triggers::SupervisorTriggerScanProgress,
        team_inbox::{InboxRecipient, InboxRole, TeamInboxIngestionView},
        team_inbox_pump::TeamSupervisorTriggerScan,
    };
    let mut view = batch(pass, more);
    view.scanned_keys = 1;
    view.eligible_teams = 1;
    let team_id = Uuid::from_u128(team);
    let project_id = Uuid::from_u128(team + 100);
    view.checkpoints.push(TeamInboxIngestionView {
        revision: 1,
        team_id,
        project_id,
        source_cursor: 10,
        inspected_events: 10,
        routed_updates: 4,
        rejected_events: 0,
        last_issue: None,
        has_more: false,
        execution_available: false,
    });
    view.trigger_scans.push(TeamSupervisorTriggerScan {
        team_id,
        team_revision: 3,
        recipient: InboxRecipient {
            project_id,
            conversation_id: Uuid::from_u128(team + 200),
            team_id,
            approved_plan_revision: 1,
            approved_plan_hash: "a".repeat(64),
            role: InboxRole::Supervisor,
            agent_id: Uuid::from_u128(team + 300),
            generation: 1,
            assignment_id: None,
            parent_agent_id: None,
            parent_generation: None,
        },
        progress: SupervisorTriggerScanProgress {
            revision: count.max(1),
            scanned_through: count.max(1) * 16,
            observed_queue_bound: count.max(1) * 16 + u64::from(backlog),
            trigger_count: count,
            has_more: backlog,
        },
        created_trigger_id: None,
        execution_available: false,
    });
    view
}

#[test]
fn trigger_backlog_accumulates_separately_and_resets_on_the_next_fair_pass() {
    let job = InboxIngestion::new();
    let calls = Arc::new(AtomicUsize::new(0));
    let count = calls.clone();
    let (third, entered) = mpsc::channel();
    let (release, wait) = mpsc::channel();
    let (ended, end) = mpsc::channel();
    let owner = job
        .start_backend(FixtureBackend {
            lock: None,
            ended: Some(ended),
            poll: Box::new(move |_| match count.fetch_add(1, Ordering::SeqCst) {
                0 => Ok(trigger_batch(1, true, 10, 3, true)),
                1 => Ok(trigger_batch(1, false, 20, 2, false)),
                2 => {
                    third.send(()).unwrap();
                    wait.recv_timeout(Duration::from_secs(5)).unwrap();
                    Ok(trigger_batch(2, false, 10, 4, false))
                }
                _ => panic!("unexpected poll after completed pass"),
            }),
        })
        .unwrap();
    entered.recv_timeout(Duration::from_secs(5)).unwrap();
    let first = job.status().unwrap();
    assert_eq!(first.phase, InboxIngestionPhase::Partial);
    assert!(coverage_backlog(&first));
    let coverage = first.coverage.unwrap();
    assert_eq!(coverage.teams_with_backlog, 0);
    assert_eq!(coverage.trigger_teams_checked, 2);
    assert_eq!(coverage.teams_with_trigger_backlog, 1);
    assert_eq!(coverage.recorded_triggers, 5);
    assert!(coverage.complete);
    release.send(()).unwrap();
    let next = await_status(&job, |s| s.coverage.as_ref().is_some_and(|c| c.pass == 2));
    assert_eq!(next.phase, InboxIngestionPhase::Waiting);
    assert!(!coverage_backlog(&next));
    let coverage = next.coverage.unwrap();
    assert_eq!(coverage.trigger_teams_checked, 1);
    assert_eq!(coverage.teams_with_trigger_backlog, 0);
    assert_eq!(coverage.recorded_triggers, 4);
    drop(owner);
    end.recv_timeout(Duration::from_secs(2)).unwrap();
    assert_eq!(calls.load(Ordering::SeqCst), 3);
}

#[test]
fn historical_trigger_count_is_not_backlog_or_execution_and_serializes_actual_wire() {
    let job = InboxIngestion::new();
    let (ended, end) = mpsc::channel();
    let owner = job
        .start_backend(FixtureBackend {
            lock: None,
            ended: Some(ended),
            poll: Box::new(|_| Ok(trigger_batch(1, false, 10, 3, false))),
        })
        .unwrap();
    let status = await_status(&job, |s| s.phase == InboxIngestionPhase::Waiting);
    assert!(!coverage_backlog(&status));
    assert_eq!(status.coverage.as_ref().unwrap().recorded_triggers, 3);
    let wire = serde_json::to_value(&status).unwrap();
    assert_eq!(wire["coverage"]["teamsWithTriggerBacklog"], 0);
    assert_eq!(
        wire["lastBatch"]["triggerScans"][0]["progress"]["triggerCount"],
        3
    );
    assert_eq!(
        wire["lastBatch"]["triggerScans"][0]["recipient"]["role"],
        "supervisor"
    );
    assert_eq!(
        wire["lastBatch"]["triggerScans"][0]["executionAvailable"],
        false
    );
    if let Some(path) = std::env::var_os("CODESWITCH_TRIGGER_PUMP_WIRE_FIXTURE") {
        use std::io::Write;
        let mut file = std::fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(path)
            .unwrap();
        file.write_all(&serde_json::to_vec_pretty(&wire).unwrap())
            .unwrap();
        file.sync_all().unwrap();
    }
    drop(owner);
    end.recv_timeout(Duration::from_secs(2)).unwrap();
}

#[test]
fn trigger_failure_keeps_successful_ingestion_visible_without_claiming_classification() {
    let job = InboxIngestion::new();
    let (ended, end) = mpsc::channel();
    let owner = job
        .start_backend(FixtureBackend {
            lock: None,
            ended: Some(ended),
            poll: Box::new(|_| {
                let mut view = trigger_batch(1, false, 10, 0, false);
                view.trigger_scans.clear();
                view.issues.push(TeamInboxPumpIssue {
                    team_id: Some(Uuid::from_u128(10)),
                    code: TeamInboxPumpIssueCode::TriggerScanUnavailable,
                });
                Ok(view)
            }),
        })
        .unwrap();
    let status = await_status(&job, |s| s.phase == InboxIngestionPhase::Partial);
    let coverage = status.coverage.unwrap();
    assert_eq!(coverage.failed_teams, 1);
    assert_eq!(coverage.trigger_teams_checked, 0);
    assert_eq!(coverage.recorded_triggers, 0);
    let last = status.last_batch.unwrap();
    assert_eq!(last.checkpoints.len(), 1);
    assert!(last.trigger_scans.is_empty());
    assert!(!last.execution_available);
    drop(owner);
    end.recv_timeout(Duration::from_secs(2)).unwrap();
}

#[test]
fn independent_check_discovery_never_changes_team_sweep_totals() {
    use codeswitch_orchestrator::team_inbox::CheckInboxDisposition;
    use codeswitch_orchestrator::team_inbox_pump::CheckDiscoveryIssue;
    for (disposition, issue, more, phase) in [
        (
            Some(CheckInboxDisposition::PendingObservation),
            None,
            false,
            InboxIngestionPhase::Partial,
        ),
        (
            None,
            Some(CheckDiscoveryIssue::ObservationUnavailable),
            false,
            InboxIngestionPhase::Partial,
        ),
        (
            Some(CheckInboxDisposition::Routed),
            None,
            true,
            InboxIngestionPhase::Running,
        ),
        (
            Some(CheckInboxDisposition::AlreadyRouted),
            None,
            false,
            InboxIngestionPhase::Waiting,
        ),
    ] {
        let job = InboxIngestion::new();
        let (ended, end) = mpsc::channel();
        let (release, wait) = mpsc::channel();
        let calls = AtomicUsize::new(0);
        let owner = job
            .start_backend(FixtureBackend {
                lock: None,
                ended: Some(ended),
                poll: Box::new(move |_| {
                    if calls.fetch_add(1, Ordering::SeqCst) != 0 {
                        let _ = wait.recv_timeout(Duration::from_secs(5));
                    }
                    let mut b = batch(7, false);
                    b.check_discovery.pass = 19;
                    b.check_discovery.scanned_keys = 1;
                    b.check_discovery.disposition = disposition;
                    b.check_discovery.issue = issue;
                    b.check_discovery.has_more = more;
                    b.check_discovery.completed_pass = !more;
                    Ok(b)
                }),
            })
            .unwrap();
        let status = await_status(&job, |s| s.last_batch.is_some());
        assert_eq!(status.phase, phase);
        let coverage = status.coverage.unwrap();
        assert_eq!(coverage.pass, 7);
        assert_eq!(coverage.scanned_keys, 2);
        assert_eq!(coverage.eligible_teams, 2);
        assert_eq!(coverage.failed_teams, 0);
        assert!(coverage.complete);
        let wire = serde_json::to_value(status.last_batch.unwrap()).unwrap();
        assert_eq!(wire["checkDiscovery"]["pass"], 19);
        assert_eq!(wire["checkDiscovery"]["scannedKeys"], 1);
        assert_eq!(wire["executionAvailable"], false);
        drop(owner);
        let _ = release.send(());
        end.recv_timeout(Duration::from_secs(2)).unwrap();
    }
}
