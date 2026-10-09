use super::*;

pub(super) fn wait_finished(task: &Task) {
    let deadline = Instant::now() + Duration::from_secs(10);
    // Keep fixture observation from contending with guarded try-lock publication.
    while !task.publication_finished.load(Ordering::Acquire) {
        assert!(
            Instant::now() < deadline,
            "actual publication did not finish"
        );
        std::thread::yield_now();
    }
    loop {
        if task
            .slot
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            return;
        }
        assert!(
            Instant::now() < deadline,
            "actual read worker did not finish"
        );
        std::thread::yield_now();
    }
}
pub(super) fn resources_weak(task: &Task) -> Weak<Resources> {
    Arc::downgrade(&task.resources().unwrap())
}
fn held(f: &Fixture, task: &Task, weak: &Weak<Resources>) {
    assert!(!task.resources_shed.load(Ordering::Acquire));
    assert!(weak.upgrade().is_some());
    let ledger = f.activity.lock().unwrap();
    assert!(ledger
        .resources
        .contains_key(&(Family::ScmRead, task.original)));
    assert!(ledger.scm_reads.contains_key(&task.original));
    assert!(ledger
        .entries
        .contains_key(&(Family::ScmRead, task.original)));
}

#[test]
fn actual_successful_consumed_joined_read_sheds_both_resources_but_not_original() {
    let f = Fixture::new();
    let task = f.task();
    let weak = resources_weak(&task);
    let original = task.original;
    let generation = task.generation;
    let request = serde_json::to_value(&task.request).unwrap();
    let mut reply = task.spawn().unwrap();
    join(&task);
    held(&f, &task, &weak); // Actual join without consumption is insufficient.
    assert!(matches!(
        poll(&mut reply),
        Poll::Ready(Ok(Delivered::Status(_)))
    ));
    drop(reply); // Normal successful consumption is not abandonment.
    assert!(!task.cancelled.load(Ordering::Acquire));
    assert!(task.observe(true).unwrap().resources_shed);
    assert!(weak.upgrade().is_none()); // Neither Task nor ledger keeps Resources.
    assert!(task.resources().is_err());
    assert!(task.spawn().is_err());
    let ledger = f.activity.lock().unwrap();
    assert_eq!(task.original, original);
    assert_eq!(task.generation, generation);
    assert_eq!(serde_json::to_value(&task.request).unwrap(), request);
    assert!(Arc::ptr_eq(&ledger.scm_reads[&original], &task));
    assert_eq!(
        ledger.entries[&(Family::ScmRead, original)].state,
        State::ReturnedRecoveryRequired
    );
    drop(ledger);
    assert!(workbench::admit(
        &f.activity,
        Family::ScmRead,
        original,
        task.request.project(),
        &task.request
    )
    .is_err());
}

#[test]
fn consumed_reply_does_not_shed_while_actual_original_thread_is_still_running() {
    let f = Fixture::new();
    let task = f.task();
    let weak = resources_weak(&task);
    let (entered, entered_wait) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    let mut reply = task
        .spawn_with(|run| {
            Ok(std::thread::spawn(move || {
                run();
                entered.send(()).unwrap();
                wait.recv_timeout(Duration::from_secs(10)).unwrap();
            }))
        })
        .unwrap();
    entered_wait.recv_timeout(Duration::from_secs(10)).unwrap();
    assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
    assert_eq!(task.observe(true).unwrap().joined, None);
    held(&f, &task, &weak);
    release.send(()).unwrap();
    wait_finished(&task);
    assert!(task.observe(true).unwrap().resources_shed);
    assert!(weak.upgrade().is_none());
}

#[test]
fn actual_abandoned_or_failed_read_cannot_earn_resource_shedding() {
    for revoke in [false, true] {
        let f = Fixture::new();
        let task = f.task();
        let weak = resources_weak(&task);
        let (entered, release) = before_publication(&task);
        let mut reply = task.spawn().unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        if revoke {
            f.sources.service.begin_execution_lifecycle().unwrap();
            release.send(()).unwrap();
            join(&task);
            assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        } else {
            drop(reply);
            release.send(()).unwrap();
            join(&task);
        }
        assert!(!task.observe(true).unwrap().resources_shed);
        held(&f, &task, &weak);
    }
}

#[test]
fn successful_reply_followed_by_actual_thread_panic_retains_uncertain_owner() {
    let f = Fixture::new();
    let task = f.task();
    let weak = resources_weak(&task);
    let mut reply = task
        .spawn_with(|run| {
            Ok(std::thread::spawn(move || {
                run();
                panic!("fixture failure after successful original publication");
            }))
        })
        .unwrap();
    wait_finished(&task);
    assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
    let observed = task.observe(true).unwrap();
    assert_eq!(observed.joined, Some(false));
    assert!(!observed.resources_shed);
    held(&f, &task, &weak);
}

#[test]
fn shedding_invalidates_old_collection_and_cannot_replace_its_original_resources() {
    let f = Fixture::new();
    let task = f.task();
    let weak = resources_weak(&task);
    let mut reply = task.spawn().unwrap();
    join(&task);
    let capture = f.activity.collect().unwrap();
    let old = capture.observe_scm_reads().unwrap();
    assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
    let new = capture.observe_scm_reads().unwrap();
    assert!(new.members.is_empty());
    assert_eq!(new.retired, (1, task.generation));
    assert!(task.resources_shed.load(Ordering::Acquire));
    assert!(task.retired.load(Ordering::Acquire));
    assert_eq!(task.slot.lock().unwrap().joined, Some(true));
    assert!(capture.revalidate_scm_reads(&old).is_err());
    capture.revalidate_scm_reads(&new).unwrap();
    assert!(weak.upgrade().is_some()); // Exact old snapshot still retains its Arc.
    drop(old);
    assert!(weak.upgrade().is_none());
    assert!(task.spawn().is_err());
    assert!(task.resources().is_err());
}

#[test]
fn poisoned_resource_slot_or_lost_scheduling_ack_preserves_every_original_arc() {
    for poison in [false, true] {
        let f = Fixture::new();
        let task = f.task();
        let weak = resources_weak(&task);
        if poison {
            let mut reply = task.spawn().unwrap();
            join(&task);
            assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
            let original = Arc::clone(&task);
            assert!(std::thread::spawn(move || {
                let _held = original.resources.lock().unwrap();
                panic!("fixture resource slot poison");
            })
            .join()
            .is_err());
            assert!(task.observe(true).is_err());
        } else {
            assert!(task
                .spawn_with(|_| Err(std::io::Error::other("fixture lost scheduler")))
                .is_err());
            assert!(!task.observe(true).unwrap().resources_shed);
        }
        held(&f, &task, &weak);
    }
}

#[test]
fn genuine_git_launch_inside_original_interval_prevents_shedding_after_join() {
    let f = Fixture::new();
    let task = f.task();
    let weak = resources_weak(&task);
    let root = f._root.path().to_path_buf();
    *task.before_publish.lock().unwrap() = Some(Box::new(move || {
        // Actual same-worker fixed Git launcher; this is not a synthesized
        // boolean or attempted process count injected into the read proof.
        codeswitch_workspace::source_control::GitEngine::discover()
            .unwrap()
            .open(&root)
            .unwrap();
    }));
    let mut reply = task.spawn().unwrap();
    join(&task);
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    drop(reply);
    assert!(!task.observe(true).unwrap().resources_shed);
    assert!(task.slot.lock().unwrap().consumed.is_none());
    held(&f, &task, &weak);
}
