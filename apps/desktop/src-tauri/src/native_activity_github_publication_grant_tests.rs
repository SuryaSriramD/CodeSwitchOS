use super::*;
use crate::native_activity::resources::tests::Fixture;
use codeswitch_orchestrator::external_connections::{
    publication_grant::PublicationRight, publication_profile::GithubPublicationConfiguration,
};
use std::time::{Duration, Instant};
fn selection(original: Uuid) -> GrantSelection {
    GrantSelection {
        setup_original: original,
        project: Uuid::new_v4(),
        project_revision: 0,
        working_copy_id: "original".into(),
        rights: vec![PublicationRight::DraftPullRequest],
    }
}
fn setup(activity: &Arc<NativeActivity>, runtime: &Arc<Mutex<DesktopRuntime>>) -> Uuid {
    github_publication_credential::prepare(
        activity,
        GithubPublicationConfiguration::for_repository("org", "repo").unwrap(),
        || Ok(Arc::clone(runtime)),
    )
    .unwrap()
    .original
}
fn finish(task: &Task, activity: &NativeActivity, stage: Stage) {
    let deadline = Instant::now() + Duration::from_secs(5);
    loop {
        task.advance(activity);
        if task.workers.lock().unwrap().slot(stage).joined {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "original native thread did not join"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
fn block(task: &Task) -> (mpsc::Receiver<()>, mpsc::Sender<()>) {
    let (entered, wait) = mpsc::channel();
    let (release, continued) = mpsc::channel();
    *task.before_work.lock().unwrap() = Some(Box::new(move || {
        entered.send(()).unwrap();
        continued.recv().unwrap();
    }));
    (wait, release)
}
#[test]
fn unregistered_setup_refuses_consent_but_retains_original_for_status_and_stop() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let original = setup(&activity, &runtime);
    let view = prepare(&activity, selection(original)).unwrap();
    let task = task(&activity, view.original).unwrap();
    finish(&task, &activity, Stage::Preview);
    let view = status(&activity, view.original).unwrap();
    assert_eq!(view.phase, Phase::RecoveryRequired);
    assert!(view.preview.is_none());
    assert_eq!(view.setup_original, original);
    stop(&activity, view.original).unwrap();
    assert!(status(&activity, view.original).unwrap().stopped);
    assert_eq!(
        approve(&activity, view.original, &"a".repeat(64))
            .unwrap()
            .phase,
        Phase::RecoveryRequired
    );
    assert!(task.workers.lock().unwrap().preview.joined);
    assert!(task.workers.lock().unwrap().preview.handle.is_none());
}
#[test]
fn actual_worker_handle_precedes_release_and_status_stop_never_wait_for_runtime_or_owner() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let original = setup(&activity, &runtime);
    let task = retain(&activity, selection(original)).unwrap();
    let (wait, release) = block(&task);
    task.start(&activity, Stage::Preview, None).unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(task.workers.lock().unwrap().preview.handle.is_some());
    assert!(!task.workers.lock().unwrap().preview.joined);
    let held_runtime = runtime.lock().unwrap();
    let held_owner = task.owner.lock().unwrap();
    let controller = Arc::clone(&activity);
    let id = task.original;
    let (send, receive) = mpsc::channel();
    let worker = std::thread::spawn(move || {
        let status = status(&controller, id);
        let stopped = stop(&controller, id);
        send.send((status, stopped)).unwrap();
    });
    let result = receive.recv_timeout(Duration::from_secs(5));
    drop(held_owner);
    drop(held_runtime);
    release.send(()).unwrap();
    worker.join().unwrap();
    let (result, stopped) = result.unwrap();
    assert_eq!(result.unwrap().phase, Phase::Preparing);
    assert!(stopped.is_ok());
    finish(&task, &activity, Stage::Preview);
    assert!(task.view().stopped);
}
#[test]
fn queued_stop_and_capture_block_worker_before_consent_source_or_store_effect() {
    for stopped in [false, true] {
        let f = Fixture::new();
        let activity = NativeActivity::new();
        let runtime = f.runtime();
        let original = setup(&activity, &runtime);
        let task = retain(&activity, selection(original)).unwrap();
        let (wait, release) = block(&task);
        task.start(&activity, Stage::Preview, None).unwrap();
        wait.recv_timeout(Duration::from_secs(5)).unwrap();
        let collection = if stopped {
            stop(&activity, task.original).unwrap();
            None
        } else {
            Some(activity.collect().unwrap())
        };
        release.send(()).unwrap();
        finish(&task, &activity, Stage::Preview);
        drop(collection);
        assert_eq!(task.view().phase, Phase::RecoveryRequired);
        assert!(task.owner.lock().unwrap().allocation.is_some());
        assert!(task.owner.lock().unwrap().grant.is_none());
    }
}
#[test]
fn repeated_concurrent_approval_cannot_spawn_another_original_stage() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let original = setup(&activity, &runtime);
    let task = retain(&activity, selection(original)).unwrap(); /* Scheduling-only fixture: no GrantOwner or vault authority. */
    task.phase.store(Phase::Preview as u8, Ordering::Release);
    let (wait, release) = block(&task);
    approve(&activity, task.original, &"a".repeat(64)).unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    let identity = task.workers.lock().unwrap().approval.original;
    approve(&activity, task.original, &"a".repeat(64)).unwrap();
    assert_eq!(task.workers.lock().unwrap().approval.original, identity);
    stop(&activity, task.original).unwrap();
    release.send(()).unwrap();
    finish(&task, &activity, Stage::Approval);
    assert_eq!(task.view().phase, Phase::RecoveryRequired);
    assert!(task.owner.lock().unwrap().grant.is_none());
}
#[test]
fn explicit_read_only_inspection_after_join_gets_distinct_poll_identity_without_retrying_approval()
{
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let original = setup(&activity, &runtime);
    let task = retain(&activity, selection(original)).unwrap();
    inspect(&activity, task.original).unwrap();
    finish(&task, &activity, Stage::Inspection);
    let first = task.workers.lock().unwrap().inspection.original;
    inspect(&activity, task.original).unwrap();
    finish(&task, &activity, Stage::Inspection);
    let workers = task.workers.lock().unwrap();
    assert_ne!(first, workers.inspection.original);
    assert_eq!(workers.retired_inspections, 1);
    assert!(!workers.approval.attempted);
    assert!(!task.view().original_commit_observed);
}
#[test]
fn unknown_setup_closed_admission_and_ledger_contention_refuse_without_backend_wait() {
    let activity = NativeActivity::new();
    assert!(prepare(&activity, selection(Uuid::new_v4())).is_err());
    assert!(list(&activity).unwrap().is_empty());
    let f = Fixture::new();
    let runtime = f.runtime();
    let original = setup(&activity, &runtime);
    let collection = activity.collect().unwrap();
    assert!(prepare(&activity, selection(original)).is_err());
    drop(collection);
    let ledger = activity.lock().unwrap();
    assert!(prepare(&activity, selection(original)).is_err());
    drop(ledger);
    assert!(list(&activity).unwrap().is_empty());
}

#[test]
fn negative_revocation_retains_one_original_worker_and_cannot_replay_approval() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let original = setup(&activity, &runtime);
    let task = retain(&activity, selection(original)).unwrap();
    let (wait, release) = block(&task);
    revoke(&activity, task.original).unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    assert!(task.control.stopped());
    let identity = task.workers.lock().unwrap().revocation.original;
    revoke(&activity, task.original).unwrap();
    assert_eq!(task.workers.lock().unwrap().revocation.original, identity);
    assert!(!task.workers.lock().unwrap().approval.attempted);
    release.send(()).unwrap();
    finish(&task, &activity, Stage::Revocation);
    assert_eq!(task.view().phase, Phase::RecoveryRequired);
    assert!(!task.view().original_revocation_observed);
    assert!(task.owner.lock().unwrap().grant.is_none());
}

#[test]
fn delayed_original_inspection_failure_keeps_observed_revocation_visible() {
    let f = Fixture::new();
    let activity = NativeActivity::new();
    let runtime = f.runtime();
    let original = setup(&activity, &runtime);
    let task = retain(&activity, selection(original)).unwrap();
    // Scheduling/metadata fixture only: no GrantOwner, Keychain item, persisted
    // approval, or execution capability is constructed by this observation.
    {
        let mut workers = task.workers.lock().unwrap();
        workers.inspection.original = Some(Uuid::new_v4());
        workers.inspection.joined = true;
        workers.inspection.pending = Some(Ok(Outcome::Inspection((true, true))));
    }
    task.advance(&activity);
    assert_eq!(task.view().phase, Phase::Revoked);
    assert!(task.view().original_revocation_observed);
    let (wait, release) = block(&task);
    inspect(&activity, task.original).unwrap();
    wait.recv_timeout(Duration::from_secs(5)).unwrap();
    release.send(()).unwrap();
    finish(&task, &activity, Stage::Inspection);
    let view = task.view();
    assert_eq!(view.phase, Phase::Revoked);
    assert!(view.original_commit_observed && view.original_revocation_observed);
    assert!(task.owner.lock().unwrap().grant.is_none());
}

#[test]
fn delayed_positive_metadata_cannot_replace_an_independently_observed_revocation() {
    use codeswitch_orchestrator::working_copy::WorkingCopyBinding;
    for approval in [false, true] {
        let f = Fixture::new();
        let activity = NativeActivity::new();
        let runtime = f.runtime();
        let original = setup(&activity, &runtime);
        let task = retain(&activity, selection(original)).unwrap();
        task.original_revocation_observed
            .store(true, Ordering::Release);
        task.phase.store(Phase::Revoked as u8, Ordering::Release);
        // Metadata scheduling only; no consent owner or native credential exists.
        let preview = GrantPreview {
            original: task.original,
            setup_original: original,
            connection: Uuid::new_v4(),
            project: task.project,
            project_name: "Fixture".into(),
            local_path: "/fixture".into(),
            working_copy: WorkingCopyBinding {
                project_id: task.project,
                working_copy_id: "original".into(),
                root_generation: "fixture".into(),
            },
            owner: "org".into(),
            repository: "repo".into(),
            rights: vec![PublicationRight::DraftPullRequest],
            digest: "a".repeat(64),
            state: if approval {
                GrantState::Approved
            } else {
                GrantState::Preview
            },
        };
        {
            let mut workers = task.workers.lock().unwrap();
            let slot = workers.slot(if approval {
                Stage::Approval
            } else {
                Stage::Preview
            });
            slot.original = Some(Uuid::new_v4());
            slot.joined = true;
            slot.pending = Some(Ok(if approval {
                Outcome::Approval(preview)
            } else {
                Outcome::Preview(preview)
            }));
        }
        task.advance(&activity);
        assert_eq!(task.view().phase, Phase::Revoked);
        assert!(task.view().preview.is_none());
        assert!(task.owner.lock().unwrap().grant.is_none());
    }
}

mod join_regressions {
    super::super::joins::consent_join_regressions!();
}
