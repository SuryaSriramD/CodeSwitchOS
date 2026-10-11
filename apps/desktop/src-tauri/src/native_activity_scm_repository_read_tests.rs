use super::*;
fn requests(f: &Fixture) -> Vec<Request> {
    let repo = git2::Repository::open(f._root.path()).unwrap();
    let mut index = repo.index().unwrap();
    index.add_path(std::path::Path::new("read.txt")).unwrap();
    index.write().unwrap();
    let tree = repo.find_tree(index.write_tree().unwrap()).unwrap();
    let sig = git2::Signature::now("Read fixture", "read@example.invalid").unwrap();
    let commit = repo
        .commit(Some("HEAD"), &sig, &sig, "read fixture", &tree, &[])
        .unwrap()
        .to_string();
    vec![
        ScmRepositoryRequest::History {
            scope: f.scope.clone(),
            cursor: None,
            limit: 50,
        },
        ScmRepositoryRequest::CommitFiles {
            scope: f.scope.clone(),
            commit: commit.clone(),
            parent: None,
        },
        ScmRepositoryRequest::CommitDiff {
            scope: f.scope.clone(),
            commit,
            parent: None,
            path: "read.txt".into(),
        },
        ScmRepositoryRequest::WorktreeRecords {
            scope: f.scope.clone(),
        },
    ]
    .into_iter()
    .map(Request::Repository)
    .collect()
}
#[test]
fn all_actual_repository_workers_deliver_once_and_require_real_join_for_retirement() {
    let f = Fixture::new();
    for request in requests(&f) {
        let task = f.task_request(request);
        let resources = shedding::resources_weak(&task);
        let mut reply = task.spawn().unwrap();
        shedding::wait_finished(&task);
        assert!(matches!(
            poll(&mut reply),
            Poll::Ready(Ok(Delivered::Repository(_)))
        ));
        assert_eq!(task.slot.lock().unwrap().joined, None);
        assert!(resources.upgrade().is_some());
        assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        drop(reply);
        task.observe(true).unwrap();
        assert!(resources.upgrade().is_none());
        assert!(task.retire_success().unwrap());
        assert!(task.spawn().is_err());
    }
}
#[test]
fn every_repository_worker_retains_uncertain_owner_after_queued_revocation_or_abandonment() {
    for kind in 0..4 {
        for mode in 0..3 {
            let f = Fixture::new();
            let task = f.task_request(requests(&f).remove(kind));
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
}
#[test]
fn repository_workers_share_bounded_join_progress_without_retiring_mutation_owners() {
    let f = Fixture::new();
    let requests = requests(&f);
    let mut prior: Option<Arc<Task>> = None;
    for n in 0..24 {
        let task = f.task_request(requests[n % requests.len()].clone());
        let mut reply = task.spawn().unwrap();
        shedding::wait_finished(&task);
        assert!(matches!(
            poll(&mut reply),
            Poll::Ready(Ok(Delivered::Repository(_)))
        ));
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
