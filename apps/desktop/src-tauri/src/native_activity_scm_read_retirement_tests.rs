use super::*;

fn completed_unjoined(f: &Fixture, number: usize) -> Vec<Arc<Task>> {
    let tasks = (0..number).map(|_| f.task()).collect::<Vec<_>>();
    let mut waiting = Vec::new();
    // Every native read reaches the post-read barrier before any is consumed;
    // no earlier worker can retire an original still preparing its own result.
    for task in &tasks {
        let (entered, release) = before_publication(task);
        let reply = task.spawn().unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        waiting.push((reply, release));
    }
    for (task, (mut reply, release)) in tasks.iter().zip(waiting) {
        release.send(()).unwrap();
        shedding::wait_finished(task);
        assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
        drop(reply);
        assert_eq!(task.slot.lock().unwrap().joined, None);
    }
    tasks
}

#[test]
fn repeated_reads_retire_only_actual_joined_consumed_originals_off_admission() {
    let f = Fixture::new();
    let mut prior: Option<Arc<Task>> = None;
    for n in 0..48 {
        let task = f.task();
        if let Some(prior) = &prior {
            // Admission itself does not join, remove, or claim success.
            assert_eq!(prior.slot.lock().unwrap().joined, None);
            assert!(!prior.retired.load(Ordering::Acquire));
        }
        let mut reply = task.spawn().unwrap();
        shedding::wait_finished(&task);
        assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
        drop(reply);
        let inner = f.activity.lock().unwrap();
        assert_eq!(inner.scm_reads_retired, n);
        assert_eq!(inner.scm_reads.len(), 1);
        assert_eq!(inner.entries.len(), 1);
        assert_eq!(inner.resources.len(), 1);
        drop(inner);
        if let Some(prior) = prior.take() {
            assert!(prior.retired.load(Ordering::Acquire));
            assert_eq!(prior.slot.lock().unwrap().joined, Some(true));
            assert!(prior.resources_shed.load(Ordering::Acquire));
            assert!(prior.observe(false).is_err());
            assert!(prior.spawn().is_err());
        }
        prior = Some(task);
    }
    let last = prior.unwrap();
    let capture = f.activity.collect().unwrap();
    let observed = capture.observe_scm_reads().unwrap();
    assert!(observed.members.is_empty());
    assert_eq!(observed.retired, (48, last.generation));
    assert_eq!(last.slot.lock().unwrap().joined, Some(true));
    capture.revalidate_scm_reads(&observed).unwrap();
}

#[test]
fn seven_held_originals_refuse_reserved_worker_and_do_not_launch_an_eighth() {
    let f = Fixture::new();
    let tasks = (0..ORDINARY).map(|_| f.task()).collect::<Vec<_>>();
    let request = Request::Status(f.scope.clone());
    assert!(workbench::admit_scm_read(&f.activity, &request).is_err());
    let inner = f.activity.lock().unwrap();
    assert_eq!(inner.scm_reads.len(), ORDINARY);
    for task in tasks {
        assert!(!task.slot.lock().unwrap().attempted);
        assert!(inner
            .resources
            .contains_key(&(Family::ScmRead, task.original)));
    }
}

#[test]
fn reserved_eighth_joins_seven_consumed_handles_and_never_admits_a_ninth() {
    let f = Fixture::new();
    let predecessors = completed_unjoined(&f, ORDINARY);
    let next = f.task();
    let (started, entered) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let mut reply = next
        .spawn_with(move |run| {
            Ok(std::thread::spawn(move || {
                started.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
                run();
            }))
        })
        .unwrap();
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    assert_eq!(f.activity.lock().unwrap().scm_reads.len(), ACTIVE);
    assert!(workbench::admit_scm_read(&f.activity, &Request::Status(f.scope.clone())).is_err());
    assert!(predecessors
        .iter()
        .all(|task| task.slot.lock().unwrap().joined.is_none()));
    release.send(()).unwrap();
    shedding::wait_finished(&next);
    assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
    drop(reply);
    assert!(predecessors
        .iter()
        .all(|task| task.retired.load(Ordering::Acquire)
            && task.slot.lock().unwrap().joined == Some(true)));
    assert_eq!(
        f.activity.lock().unwrap().scm_reads_retired,
        ORDINARY as u64
    );
    // New work progresses without an explicit collection or an async OS join.
    let again = f.task();
    let mut reply = again.spawn().unwrap();
    shedding::wait_finished(&again);
    assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
    assert!(next.retired.load(Ordering::Acquire));
    again.observe(true).unwrap();
}

#[test]
fn concurrent_retirement_admission_preserves_one_removal_and_stale_ticket_refusal() {
    let f = Fixture::new();
    let task = completed_unjoined(&f, 1).pop().unwrap();
    task.observe(true).unwrap();
    let original = task.original;
    let generation = task.generation;
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let a = Arc::clone(&task);
    let b = Arc::clone(&barrier);
    let retire = std::thread::spawn(move || {
        b.wait();
        a.retire_success()
    });
    let owner = Arc::clone(&f.activity);
    let request = Request::Status(f.scope.clone());
    let b = Arc::clone(&barrier);
    let admit = std::thread::spawn(move || {
        b.wait();
        workbench::admit_scm_read(&owner, &request)
    });
    barrier.wait();
    assert!(retire.join().unwrap().unwrap());
    let pending = admit.join().unwrap().unwrap();
    let new = pending
        .bind_runtime(&f.runtime)
        .unwrap()
        .retain_scm_read(&f.runtime, Request::Status(f.scope.clone()))
        .unwrap();
    assert_ne!(new.original, original);
    assert!(new.generation > generation);
    assert!(!task.retire_success().unwrap());
    assert_eq!(f.activity.lock().unwrap().scm_reads_retired, 1);
    let mut stale = Ticket {
        owner: Arc::clone(&f.activity),
        family: Family::ScmRead,
        original,
        generation,
        returned: true,
    };
    assert!(stale.begin().is_err());
    assert!(task.observe(true).is_err());
    assert!(f.activity.admit(Family::ScmRead, original).is_err());
    assert!(workbench::admit(
        &f.activity,
        Family::ScmRead,
        original,
        f.scope.expected_project_id,
        &task.request
    )
    .is_err());
    // A real mutation identity remains retained and returns Existing, unchanged.
    let mutation = Uuid::new_v4();
    let first = workbench::admit(
        &f.activity,
        Family::Scm,
        mutation,
        f.scope.expected_project_id,
        &task.request,
    )
    .unwrap();
    assert!(matches!(first, workbench::Admission::New(_)));
    drop(first);
    assert!(matches!(
        workbench::admit(
            &f.activity,
            Family::Scm,
            mutation,
            f.scope.expected_project_id,
            &task.request
        ),
        Ok(workbench::Admission::Existing)
    ));
}

#[test]
fn unknown_poisoned_abandoned_and_failed_joins_never_earn_retirement() {
    for mode in 0..4 {
        let f = Fixture::new();
        let task = f.task();
        let resources = shedding::resources_weak(&task);
        let mut reply = if mode == 3 {
            task.spawn_with(|run| {
                Ok(std::thread::spawn(move || {
                    run();
                    panic!("actual post-publication thread failure");
                }))
            })
            .unwrap()
        } else {
            task.spawn().unwrap()
        };
        shedding::wait_finished(&task);
        if mode == 2 {
            drop(reply);
        } else {
            assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
            drop(reply);
        }
        let mut lost = None;
        if mode == 0 {
            // Keep the genuine handle outside the slot; missing custody cannot
            // be replaced by finished status. This test still joins it below.
            lost = task.slot.lock().unwrap().handle.take();
        } else if mode == 1 {
            let owned = Arc::clone(&task);
            let _ = std::thread::spawn(move || {
                let _guard = owned.slot.lock().unwrap();
                panic!("poison original slot");
            })
            .join();
        } else {
            task.observe(true).unwrap();
        }
        assert!(!admission_available_for_task(&f, &task));
        assert!(!matches!(task.retire_success(), Ok(true)));
        assert!(resources.upgrade().is_some());
        assert!(f
            .activity
            .lock()
            .unwrap()
            .scm_reads
            .contains_key(&task.original));
        if let Some(handle) = lost {
            handle.join().unwrap();
        }
        if mode == 1 {
            let handle = task
                .slot
                .lock()
                .unwrap_or_else(|p| p.into_inner())
                .handle
                .take()
                .unwrap();
            handle.join().unwrap();
        }
    }
}
fn admission_available_for_task(f: &Fixture, task: &Task) -> bool {
    task.reusable(&f.activity.lock().unwrap())
}

#[test]
fn retirement_invalidates_old_collection_generation_without_settling_other_families() {
    let f = Fixture::new();
    let task = completed_unjoined(&f, 1).pop().unwrap();
    let other = f.activity.admit(Family::Scm, Uuid::new_v4()).unwrap();
    let capture = f.activity.collect().unwrap();
    let before = capture.observe().unwrap();
    let reads = capture.observe_scm_reads().unwrap();
    assert!(capture.revalidate(&before).is_err());
    assert_eq!(reads.retired, (1, task.generation));
    assert!(reads.members.is_empty());
    let ledger = f.activity.lock().unwrap();
    assert_eq!(ledger.entries.len(), 1);
    assert_eq!(
        ledger.entries[&(Family::Scm, other.original)].state,
        State::Held
    );
    drop(ledger);
    capture.revalidate_scm_reads(&reads).unwrap();
}

#[test]
fn legacy_inspection_originals_are_separate_and_never_retired_by_fixed_read_collection() {
    let f = Fixture::new();
    let id = Uuid::new_v4();
    let request = ("history", f.scope.clone());
    let workbench::Admission::New(pending) = workbench::admit(
        &f.activity,
        Family::ScmInspection,
        id,
        f.scope.expected_project_id,
        &request,
    )
    .unwrap() else {
        panic!("new original");
    };
    let legacy = pending.bind_runtime(&f.runtime).unwrap();
    let legacy_resources = Arc::downgrade(legacy.resources());
    legacy.returned().unwrap();
    let task = completed_unjoined(&f, 1).pop().unwrap();
    let capture = f.activity.collect().unwrap();
    let reads = capture.observe_scm_reads().unwrap();
    assert!(reads.members.is_empty());
    assert!(task.retired.load(Ordering::Acquire));
    assert!(legacy_resources.upgrade().is_some());
    assert!(matches!(
        workbench::admit(
            &f.activity,
            Family::ScmInspection,
            id,
            f.scope.expected_project_id,
            &request
        ),
        Ok(workbench::Admission::Existing)
    ));
    let inner = f.activity.lock().unwrap();
    assert_eq!(inner.entries.len(), 1);
    assert_eq!(
        inner.entries[&(Family::ScmInspection, id)].state,
        State::ReturnedRecoveryRequired
    );
    assert!(inner.resources.contains_key(&(Family::ScmInspection, id)));
}
