//! Joined original Skill save/Store/paired-lease activity tests. Native chooser
//! callbacks are inert closures; output files are disposable fixture paths.
use super::*;
use crate::native_activity::{
    skills_save::{Reply, Task, TaskView},
    Family, NativeActivity, State,
};
use std::{
    future::Future,
    pin::Pin,
    sync::{
        atomic::{AtomicBool, AtomicUsize, Ordering},
        mpsc, Barrier,
    },
    task::{Context, Poll, Waker},
    time::{Duration, Instant},
};
fn tracked() -> (Arc<NativeActivity>, Arc<Registry>) {
    let activity = NativeActivity::new();
    let registry = Arc::new(Registry::with_activity(&activity));
    (activity, registry)
}
fn task(original: &RunningOriginal) -> Arc<Task> {
    original.task.as_ref().unwrap().upgrade().unwrap()
}
fn joined(task: &Task) -> TaskView {
    let deadline = Instant::now() + Duration::from_secs(3);
    loop {
        if let Ok(view) = task.test_observe(true) {
            if view.joined.is_some() {
                return view;
            }
        }
        assert!(
            Instant::now() < deadline,
            "original Skills worker did not join"
        );
        std::thread::yield_now();
    }
}
fn poll(reply: &mut Reply) -> Poll<Result<View, String>> {
    Pin::new(reply).poll(&mut Context::from_waker(Waker::noop()))
}
#[test]
fn lost_ipc_chooser_retains_actual_worker_and_original_before_callback() {
    let f = Fixture::new();
    let (activity, registry) = tracked();
    let request = f.request();
    let original = f.begin(&registry, &request);
    let task = task(&original);
    let expected_task = Arc::downgrade(&task);
    let (entered, ready) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let calls = Arc::new(AtomicUsize::new(0));
    let called = Arc::clone(&calls);
    let mut reply = task
        .spawn(original, move || {
            assert!(expected_task.upgrade().unwrap().test_handle_retained());
            called.fetch_add(1, Ordering::SeqCst);
            entered.send(()).unwrap();
            wait.recv_timeout(Duration::from_secs(3)).unwrap();
            Ok(None)
        })
        .unwrap();
    ready.recv_timeout(Duration::from_secs(3)).unwrap();
    assert!(poll(&mut reply).is_pending());
    drop(reply);
    assert!(matches!(
        registry
            .begin(&f.held, &request, &Arc::new(AtomicBool::new(false)))
            .unwrap(),
        Begin::Observe(_)
    ));
    let collection = activity.collect().unwrap();
    let before = collection.observe_skills_saves().unwrap();
    assert_eq!(before.tasks().count(), 1);
    assert_eq!(before.tasks().next().unwrap().state, State::Held);
    release.send(()).unwrap();
    assert_eq!(joined(&task).state, State::ReturnedRecoveryRequired);
    assert!(collection.revalidate_skills_saves(&before).is_err());
    let observed = collection.observe_skills_saves().unwrap();
    collection.revalidate_skills_saves(&observed).unwrap();
    assert_eq!(
        registry
            .inspect(&f.held, &request)
            .unwrap()
            .receipt
            .unwrap()
            .stage,
        SkillSaveStage::Cancelled
    );
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    assert!(!f.destination().exists());
    assert!(!collection.observe().unwrap().missing_coverage().is_empty());
}
#[test]
fn collection_prevents_new_intent_and_prevents_unreleased_original_chooser() {
    let f = Fixture::new();
    let (activity, registry) = tracked();
    let request = f.request();
    let collection = activity.collect().unwrap();
    assert!(registry
        .begin(&f.held, &request, &Arc::new(AtomicBool::new(false)))
        .is_err());
    assert!(f
        .held
        .service
        .skill_save_status(&f.held.session, &request)
        .unwrap()
        .is_none());
    assert_eq!(
        collection.observe_skills_saves().unwrap().tasks().count(),
        0
    );
    collection.reopen().unwrap();
    let request = f.request();
    let original = f.begin(&registry, &request);
    let task = task(&original);
    let collection = activity.collect().unwrap();
    assert!(task
        .spawn(original, || panic!("closed collection opened chooser"))
        .is_err());
    let observed = collection.observe_skills_saves().unwrap();
    assert_eq!(
        observed.tasks().next().unwrap().state,
        State::LostRecoveryRequired
    );
    assert!(!observed.tasks().next().unwrap().attached);
    assert_eq!(
        registry
            .inspect(&f.held, &request)
            .unwrap()
            .receipt
            .unwrap()
            .stage,
        SkillSaveStage::Prepared
    );
    assert!(!f.destination().exists());
}
#[test]
fn lost_callback_and_partial_output_remain_held_after_registry_and_caller_loss() {
    let f = Fixture::new();
    let (activity, registry) = tracked();
    let request = f.request();
    let original = f.begin(&registry, &request);
    let task = task(&original);
    let destination = f.destination();
    let path = destination.clone();
    let reply = task
        .spawn(original, move || {
            crate::native_export_save::RetainedExportFile::fail_after_write();
            Ok(Some(path))
        })
        .unwrap();
    drop(reply);
    let view = joined(&task);
    assert!(view.slot.target_retained && view.slot.written_bytes > 0);
    assert_eq!(view.slot.activity, Activity::RecoveryRequired);
    let bytes = fs::read(&destination).unwrap();
    assert_eq!(
        registry
            .inspect(&f.held, &request)
            .unwrap()
            .receipt
            .unwrap()
            .stage,
        SkillSaveStage::RecoveryRequired
    );
    let service = Arc::downgrade(&f.held.service);
    let registry_weak = Arc::downgrade(&registry);
    drop(registry);
    drop(f.held);
    assert!(registry_weak.upgrade().is_none());
    assert!(service.upgrade().is_some());
    assert!(matches!(
        RetainedApplicationLock::acquire(&f.base),
        Err(BackupError::Busy)
    ));
    assert!(matches!(
        RetainedApplicationLock::acquire(&f.selected),
        Err(BackupError::Busy)
    ));
    assert_eq!(fs::read(destination).unwrap(), bytes);
    let activity_weak = Arc::downgrade(&activity);
    drop(task);
    drop(activity);
    assert!(activity_weak.upgrade().is_none());
    assert!(service.upgrade().is_none());
}
#[test]
fn scheduling_failure_and_post_spawn_collection_cannot_call_chooser_or_recreate_owner() {
    for after_spawn in [false, true] {
        let f = Fixture::new();
        let (activity, registry) = tracked();
        let request = f.request();
        let original = f.begin(&registry, &request);
        let task = task(&original);
        let capture = Arc::clone(&activity);
        let result = task.test_spawn_with(
            original,
            || panic!("failed handoff opened chooser"),
            move |work| {
                if !after_spawn {
                    return Err(std::io::Error::other("synthetic original spawn failure"));
                }
                let handle = std::thread::spawn(work);
                drop(capture.collect().unwrap()); // closure remains sticky before worker release
                Ok(handle)
            },
        );
        assert!(result.is_err());
        if after_spawn {
            let view = joined(&task);
            assert!(view.attached);
            assert!(!view.released);
        } else {
            assert!(!task.test_observe(false).unwrap().attached);
        }
        assert!(matches!(
            registry
                .begin(&f.held, &request, &Arc::new(AtomicBool::new(false)))
                .unwrap(),
            Begin::Observe(_)
        ));
        assert!(!f.destination().exists());
    }
}
#[test]
fn actual_chooser_panic_keeps_original_receipt_and_unknown_output_owner() {
    let f = Fixture::new();
    let (activity, registry) = tracked();
    let request = f.request();
    let original = f.begin(&registry, &request);
    let task = task(&original);
    let mut reply = task
        .spawn(original, || panic!("synthetic chooser callback panic"))
        .unwrap();
    let view = joined(&task);
    assert_eq!(view.state, State::ReturnedRecoveryRequired);
    assert_eq!(view.slot.activity, Activity::RecoveryRequired);
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    assert_eq!(
        registry
            .inspect(&f.held, &request)
            .unwrap()
            .receipt
            .unwrap()
            .stage,
        SkillSaveStage::Prepared
    );
    assert_eq!(
        activity
            .collect()
            .unwrap()
            .observe_skills_saves()
            .unwrap()
            .tasks()
            .count(),
        1
    );
    assert!(!f.destination().exists());
}
#[test]
fn poisoned_slot_or_missing_actual_handle_never_yields_complete_family_observation() {
    for poison in [false, true] {
        let f = Fixture::new();
        let (activity, registry) = tracked();
        let request = f.request();
        let original = f.begin(&registry, &request);
        let task = task(&original);
        if poison {
            let slot = Arc::clone(&original.entry);
            assert!(std::thread::spawn(move || {
                let _slot = slot.lock().unwrap();
                panic!("poison original slot");
            })
            .join()
            .is_err());
            drop(original);
        } else {
            drop(task.spawn(original, || Ok(None)).unwrap());
            // Join the real finished thread but deliberately lose its retained
            // joined evidence. Neither body receipt nor return fills this hole.
            task.test_lose_joined_handle();
        }
        let collection = activity.collect().unwrap();
        assert!(collection.observe_skills_saves().is_err());
        assert_eq!(collection.observe().unwrap().entries().len(), 1);
    }
}
#[test]
fn raw_family_entry_without_original_slot_is_explicitly_unavailable() {
    let activity = NativeActivity::new();
    let ticket = activity.admit(Family::SkillsSave, Uuid::new_v4()).unwrap();
    drop(ticket);
    assert!(activity.collect().unwrap().observe_skills_saves().is_err());
}
#[test]
fn duplicate_concurrent_begin_has_only_one_native_slot_task_and_intent() {
    let f = Arc::new(Fixture::new());
    let (activity, registry) = tracked();
    let request = f.request();
    let start = Arc::new(Barrier::new(2));
    let busy = Arc::new(AtomicBool::new(false));
    let handles = (0..2)
        .map(|_| {
            let f = Arc::clone(&f);
            let registry = Arc::clone(&registry);
            let request = request.clone();
            let start = Arc::clone(&start);
            let busy = Arc::clone(&busy);
            std::thread::spawn(move || {
                start.wait();
                registry.begin(&f.held, &request, &busy)
            })
        })
        .collect::<Vec<_>>();
    let results = handles
        .into_iter()
        .map(|h| h.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Ok(Begin::Original(_))))
            .count(),
        1
    );
    drop(results);
    let observed = activity.collect().unwrap().observe_skills_saves().unwrap();
    assert_eq!(observed.tasks().count(), 1);
    assert_eq!(
        observed.tasks().next().unwrap().state,
        State::LostRecoveryRequired
    );
    assert_eq!(registry.entries.lock().unwrap().len(), 1);
    assert!(!f.destination().exists());
}
#[test]
fn restarted_registry_and_read_only_receipt_inspection_never_create_activity_owner() {
    let f = Fixture::new();
    let (activity, registry) = tracked();
    let request = f.request();
    drop(f.begin(&registry, &request));
    drop(registry);
    drop(activity);
    let (new_activity, new_registry) = tracked();
    assert!(matches!(
        new_registry
            .begin(&f.held, &request, &Arc::new(AtomicBool::new(false)))
            .unwrap(),
        Begin::Observe(_)
    ));
    assert_eq!(
        new_registry
            .inspect(&f.held, &request)
            .unwrap()
            .receipt
            .unwrap()
            .stage,
        SkillSaveStage::Prepared
    );
    assert!(new_registry.entries.lock().unwrap().is_empty());
    assert_eq!(
        new_activity
            .collect()
            .unwrap()
            .observe_skills_saves()
            .unwrap()
            .tasks()
            .count(),
        0
    );
    // Historical receipt remains an independent durable obligation; this empty
    // process-local set is never a complete global census or activation proof.
    assert!(!f.destination().exists());
}
#[test]
fn current_source_core_and_lifecycle_drift_keep_admitted_owner_without_output() {
    for kind in ["source", "core", "deleting"] {
        let f = Fixture::new();
        let (activity, registry) = tracked();
        let request = f.request();
        let original = f.begin(&registry, &request);
        let task = task(&original);
        match kind {
            "source" => {
                Fixture::import(&f.held, &f.scope, "later", 1);
            }
            "core" => {
                f.held.service.begin_execution_lifecycle().unwrap();
            }
            _ => f.fence(kind),
        }
        let path = f.destination();
        let mut reply = task.spawn(original, move || Ok(Some(path))).unwrap();
        let view = joined(&task);
        assert_eq!(view.slot.activity, Activity::RecoveryRequired);
        assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        assert!(!f.destination().exists());
        assert_eq!(
            activity
                .collect()
                .unwrap()
                .observe_skills_saves()
                .unwrap()
                .tasks()
                .count(),
            1
        );
    }
}
#[test]
fn original_binding_replacement_and_lost_ledger_cannot_mint_new_preparation() {
    let f = Fixture::new();
    let (activity, registry) = tracked();
    let request = f.request();
    let original = f.begin(&registry, &request);
    let task = task(&original);
    let other = Fixture::new();
    original.entry.lock().unwrap().held.session = Arc::clone(&other.held.session);
    assert!(task.test_observe(false).is_err());
    let mut reply = task
        .spawn(original, || panic!("foreign resource reached chooser"))
        .unwrap();
    // Callback stores refusal; observation intentionally stays unavailable.
    task.test_lose_joined_handle();
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    drop(reply);
    drop(task);
    drop(activity);
    assert!(registry
        .begin(&f.held, &f.request(), &Arc::new(AtomicBool::new(false)))
        .is_err());
    assert!(!f.destination().exists());
}

#[test]
fn completed_tasks_still_consume_owner_budget_before_ninth_intent_even_in_new_registry() {
    let f = Fixture::new();
    let (activity, registry) = tracked();
    for _ in 0..8 {
        let request = f.request();
        let original = f.begin(&registry, &request);
        let task = task(&original);
        let path = f.selected.join(format!("{}.json", request.save_request_id));
        let mut reply = task.spawn(original, move || Ok(Some(path))).unwrap();
        let view = joined(&task);
        assert!(view.slot.target_retained);
        assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
        assert_eq!(
            registry
                .inspect(&f.held, &request)
                .unwrap()
                .receipt
                .unwrap()
                .stage,
            SkillSaveStage::Saved
        );
    }
    assert_eq!(registry.entries.lock().unwrap().len(), 8);
    for registry in [registry, Arc::new(Registry::with_activity(&activity))] {
        let request = f.request();
        assert!(registry
            .begin(&f.held, &request, &Arc::new(AtomicBool::new(false)))
            .is_err());
        assert!(f
            .held
            .service
            .skill_save_status(&f.held.session, &request)
            .unwrap()
            .is_none());
    }
    assert_eq!(
        activity
            .collect()
            .unwrap()
            .observe_skills_saves()
            .unwrap()
            .tasks()
            .count(),
        8
    );
}
#[test]
fn original_preparation_failures_keep_conservative_charges_before_next_capture() {
    let f = Fixture::new();
    let (activity, registry) = tracked();
    for _ in 0..2 {
        let mut request = f.request();
        request.expected_registry_revision = 99;
        assert!(registry
            .begin(&f.held, &request, &Arc::new(AtomicBool::new(false)))
            .is_err());
        assert!(f
            .held
            .service
            .skill_save_status(&f.held.session, &request)
            .unwrap()
            .is_none());
    }
    assert_eq!(
        registry
            .entries
            .lock()
            .unwrap()
            .values()
            .map(|r| r.bytes)
            .sum::<usize>(),
        2 * RESERVATION
    );
    // Even a different Registry cannot bypass the family's retained 56 MiB by
    // preparing another 28 MiB original behind a fresh accounting container.
    let replacement = Arc::new(Registry::with_activity(&activity));
    let request = f.request();
    assert!(replacement
        .begin(&f.held, &request, &Arc::new(AtomicBool::new(false)))
        .is_err());
    assert!(f
        .held
        .service
        .skill_save_status(&f.held.session, &request)
        .unwrap()
        .is_none());
    assert!(!f.destination().exists());
}
