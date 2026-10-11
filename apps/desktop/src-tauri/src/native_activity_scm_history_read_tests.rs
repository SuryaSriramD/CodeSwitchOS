use super::*;
fn request(f: &Fixture) -> Request {
    Request::History(ScmHistoryRequest {
        scope: f.scope.clone(),
        working_copy: None,
        cursor: None,
    })
}
#[test]
fn actual_history_empty_page_consumption_and_join_earn_only_original_retirement() {
    let f = Fixture::new();
    let task = f.task_request(request(&f));
    let resources = shedding::resources_weak(&task);
    let mut reply = task.spawn().unwrap();
    shedding::wait_finished(&task);
    assert!(
        matches!(poll(&mut reply),Poll::Ready(Ok(Delivered::History(v))) if v.project_id==f.scope.expected_project_id && v.page.commits.is_empty())
    );
    assert_eq!(task.slot.lock().unwrap().joined, None);
    assert!(resources.upgrade().is_some());
    drop(reply);
    task.observe(true).unwrap();
    assert!(resources.upgrade().is_none());
    assert!(task.retire_success().unwrap());
    assert!(task.spawn().is_err());
}
#[test]
fn queued_history_revocation_or_abandonment_retains_original_resources() {
    for mode in 0..3 {
        let f = Fixture::new();
        let task = f.task_request(request(&f));
        let resources = shedding::resources_weak(&task);
        let (entered, release) = before_publication(&task);
        let reply = task.spawn().unwrap();
        entered.recv_timeout(Duration::from_secs(10)).unwrap();
        let mut reply = Some(reply);
        match mode {
            0 => {
                f.sources.service.begin_execution_lifecycle().unwrap();
            }
            1 => f.deleting(),
            _ => drop(reply.take()),
        }
        release.send(()).unwrap();
        join(&task);
        if let Some(mut reply) = reply {
            assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        }
        assert!(!task.retire_success().unwrap());
        assert!(resources.upgrade().is_some());
        assert!(f
            .activity
            .lock()
            .unwrap()
            .scm_reads
            .contains_key(&task.original));
    }
}
#[test]
fn actual_history_and_worktree_workers_share_reserved_join_progress() {
    let f = Fixture::new();
    let mut prior: Option<Arc<Task>> = None;
    for n in 0_usize..24 {
        let r = if n.is_multiple_of(2) {
            request(&f)
        } else {
            Request::WorkingCopies(ScmWorkingCopiesRequest {
                scope: f.scope.clone(),
                working_copy: None,
            })
        };
        let task = f.task_request(r);
        let mut reply = task.spawn().unwrap();
        shedding::wait_finished(&task);
        assert!(matches!(poll(&mut reply), Poll::Ready(Ok(_))));
        drop(reply);
        if let Some(old) = prior.take() {
            assert!(old.retired.load(Ordering::Acquire));
            assert_eq!(old.slot.lock().unwrap().joined, Some(true));
        }
        assert_eq!(f.activity.lock().unwrap().scm_reads.len(), 1);
        prior = Some(task);
    }
    let collection = f.activity.collect().unwrap();
    assert!(collection.observe_scm_reads().unwrap().members.is_empty());
}
