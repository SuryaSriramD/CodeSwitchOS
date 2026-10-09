use super::*;

fn request(f: &Fixture) -> Request {
    Request::WorkingCopies(ScmWorkingCopiesRequest {
        scope: f.scope.clone(),
        working_copy: None,
    })
}

#[test]
fn actual_worktree_list_consumption_join_and_retirement_drop_only_read_resources() {
    let f = Fixture::new();
    let task = f.task_request(request(&f));
    let resources = shedding::resources_weak(&task);
    let mut reply = task.spawn().unwrap();
    shedding::wait_finished(&task);
    assert!(
        matches!(poll(&mut reply), Poll::Ready(Ok(Delivered::WorkingCopies(v)))
        if v.project_id == f.scope.expected_project_id && v.working_copies.len() == 1)
    );
    assert!(task.slot.lock().unwrap().consumed.is_some());
    assert_eq!(task.slot.lock().unwrap().joined, None);
    assert!(resources.upgrade().is_some());
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    drop(reply);
    task.observe(true).unwrap();
    assert!(task.resources_shed.load(Ordering::Acquire));
    assert!(resources.upgrade().is_none());
    assert!(task.retire_success().unwrap());
    assert!(task.observe(false).is_err());
    assert!(task.spawn().is_err());
    assert!(f.activity.lock().unwrap().scm_reads.is_empty());
}

#[test]
fn queued_worktree_read_revocation_never_earns_success_or_retirement() {
    for core in [false, true] {
        let f = Fixture::new();
        let task = f.task_request(request(&f));
        let resources = shedding::resources_weak(&task);
        let (entered, release) = before_publication(&task);
        let mut reply = task.spawn().unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        if core {
            f.sources.service.begin_execution_lifecycle().unwrap();
        } else {
            f.deleting();
        }
        release.send(()).unwrap();
        join(&task);
        assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        assert!(task.slot.lock().unwrap().consumed.is_none());
        assert!(!task.retire_success().unwrap());
        assert!(resources.upgrade().is_some());
        assert!(Arc::ptr_eq(
            &f.activity.lock().unwrap().scm_reads[&task.original],
            &task
        ));
    }
}

#[test]
fn status_and_worktree_reads_share_bounded_actual_join_progress() {
    let f = Fixture::new();
    let mut prior: Option<Arc<Task>> = None;
    for n in 0_usize..24 {
        let task = if n.is_multiple_of(2) {
            f.task_request(request(&f))
        } else {
            f.task()
        };
        let mut reply = task.spawn().unwrap();
        shedding::wait_finished(&task);
        assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
        drop(reply);
        if let Some(previous) = prior.take() {
            assert!(previous.retired.load(Ordering::Acquire));
            assert_eq!(previous.slot.lock().unwrap().joined, Some(true));
        }
        assert_eq!(f.activity.lock().unwrap().scm_reads.len(), 1);
        prior = Some(task);
    }
    let capture = f.activity.collect().unwrap();
    let observation = capture.observe_scm_reads().unwrap();
    assert!(observation.members.is_empty());
    assert_eq!(observation.retired.0, 24);
    capture.revalidate_scm_reads(&observation).unwrap();
}

#[test]
fn abandoned_worktree_reply_retains_original_resources_after_actual_join() {
    let f = Fixture::new();
    let task = f.task_request(request(&f));
    let resources = shedding::resources_weak(&task);
    let (entered, release) = before_publication(&task);
    let reply = task.spawn().unwrap();
    entered.recv_timeout(Duration::from_secs(10)).unwrap();
    drop(reply);
    release.send(()).unwrap();
    join(&task);
    assert!(task.cancelled.load(Ordering::Acquire));
    assert!(!task.retire_success().unwrap());
    assert!(resources.upgrade().is_some());
    assert!(f
        .activity
        .lock()
        .unwrap()
        .scm_reads
        .contains_key(&task.original));
}
