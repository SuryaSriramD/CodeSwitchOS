use super::super::tests::{wait_return, Fixture};
use super::*;
use std::{
    task::Wake,
    time::{Duration, Instant},
};
struct Notified(AtomicBool);
impl Wake for Notified {
    fn wake(self: Arc<Self>) {
        self.0.store(true, Ordering::Release);
    }
}
fn poll(reply: &mut Reply) -> Poll<Result<Option<ScmOperation>>> {
    let waker = Waker::from(Arc::new(Notified(AtomicBool::new(false))));
    Pin::new(reply).poll(&mut Context::from_waker(&waker))
}
fn finished(read: &Read) {
    let end = Instant::now() + Duration::from_secs(10);
    while !read.publication_finished.load(Ordering::Acquire) {
        assert!(Instant::now() < end, "original publication did not return");
        std::thread::yield_now();
    }
    loop {
        if read
            .slot
            .lock()
            .unwrap()
            .handle
            .as_ref()
            .is_some_and(JoinHandle::is_finished)
        {
            break;
        }
        assert!(Instant::now() < end, "original inspection did not return");
        std::thread::yield_now();
    }
}
fn joined(read: &Read) {
    finished(read);
    assert_eq!(read.observe(true).unwrap().joined, Some(true));
}
fn complete(f: &Fixture) -> Arc<Task> {
    let task = f.task();
    drop(task.spawn().unwrap());
    wait_return(&task);
    task
}
#[test]
fn exact_inspection_keeps_parent_work_and_consumes_only_its_response() {
    let f = Fixture::new();
    let parent = complete(&f);
    let runtime = f.sources.runtime();
    let completion = Arc::clone(parent.native.lock().unwrap().completion.as_ref().unwrap());
    std::fs::write(
        f.root.path().join("original.txt"),
        "later uncommitted content\n",
    )
    .unwrap();
    let read = retain(&parent, &runtime, f.lookup()).unwrap();
    let mut reply = read.spawn().unwrap();
    assert!(read.slot.lock().unwrap().handle.is_some());
    joined(&read);
    assert!(
        matches!(poll(&mut reply),Poll::Ready(Ok(Some(v))) if v.request_id==f.request.request_id)
    );
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    assert!(Arc::ptr_eq(
        &completion,
        parent.native.lock().unwrap().completion.as_ref().unwrap()
    ));
    assert!(parent.native.lock().unwrap().work.is_some());
    assert_eq!(f.indexed().unwrap(), b"original Git input\n");
}
#[test]
fn closed_collection_allows_only_original_recovery_and_invalidates_observation() {
    let f = Fixture::new();
    let parent = complete(&f);
    let runtime = f.sources.runtime();
    let collection = f.activity.collect().unwrap();
    let before = collection.observe().unwrap();
    let read = retain(&parent, &runtime, f.lookup()).unwrap();
    let mut reply = read.spawn().unwrap();
    joined(&read);
    assert!(matches!(poll(&mut reply), Poll::Ready(Ok(Some(_)))));
    assert!(collection.revalidate(&before).is_err());
    assert!(parent.native.lock().unwrap().work.is_some());
    assert!(read.spawn().is_err());
}
#[test]
fn original_inspection_revoked_before_publication_refuses_content_without_replay() {
    let f = Fixture::new();
    let parent = complete(&f);
    let runtime = f.sources.runtime();
    let read = retain(&parent, &runtime, f.lookup()).unwrap();
    let (entered, reached) = mpsc::sync_channel(1);
    let (release, wait) = mpsc::sync_channel(1);
    *read.before_publish.lock().unwrap() = Some(Box::new(move || {
        entered.send(()).unwrap();
        wait.recv_timeout(Duration::from_secs(10)).unwrap();
    }));
    let mut reply = read.spawn().unwrap();
    reached.recv_timeout(Duration::from_secs(10)).unwrap();
    f.sources.service.begin_execution_lifecycle().unwrap();
    release.send(()).unwrap();
    joined(&read);
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    assert!(parent.native.lock().unwrap().work.is_some());
    assert_eq!(f.indexed().unwrap(), b"original Git input\n");
}
#[test]
fn joined_consumed_inspection_stacks_shed_without_evicting_parent_original() {
    let f = Fixture::new();
    let parent = complete(&f);
    let runtime = f.sources.runtime();
    for _ in 0..FAMILY_OUTSTANDING + 3 {
        let read = retain(&parent, &runtime, f.lookup()).unwrap();
        let mut reply = read.spawn().unwrap();
        joined(&read);
        assert!(matches!(poll(&mut reply), Poll::Ready(Ok(Some(_)))));
    }
    assert!(parent.inspections.lock().unwrap().len() <= 2);
    let ledger = f.activity.lock().unwrap();
    assert!(Arc::ptr_eq(&ledger.scm_tasks[&parent.original], &parent));
    assert_eq!(ledger.scm_tasks.len(), 1);
    assert_eq!(ledger.entries.len(), 1);
}
#[test]
fn lost_inspection_scheduler_never_releases_a_second_same_child() {
    let f = Fixture::new();
    let parent = complete(&f);
    let runtime = f.sources.runtime();
    let read = retain(&parent, &runtime, f.lookup()).unwrap();
    assert!(read
        .spawn_with(|_| Err(std::io::Error::other("lost scheduler")))
        .is_err());
    assert!(read.slot.lock().unwrap().attempted);
    assert!(read.spawn().is_err());
    assert!(parent.native.lock().unwrap().work.is_some());
    assert_eq!(parent.inspections.lock().unwrap().len(), 1);
}

#[test]
fn occupied_existing_action_cannot_substitute_a_different_original_request() {
    let f = Fixture::new();
    let parent = complete(&f);
    let runtime = f.sources.runtime();
    let mut request = f.request.clone();
    request.state_token.push_str("different");
    let mut future = Box::pin(existing(Arc::clone(&parent), &runtime, request));
    let waker = Waker::from(Arc::new(Notified(AtomicBool::new(false))));
    assert!(matches!(
        future.as_mut().poll(&mut Context::from_waker(&waker)),
        Poll::Ready(Err(_))
    ));
    assert!(parent.inspections.lock().unwrap().is_empty());
    assert_eq!(f.indexed().unwrap(), b"original Git input\n");
}

#[test]
fn seven_actual_held_children_refuse_the_reserved_progress_slot() {
    let mut f = Fixture::new();
    let runtime = f.sources.runtime();
    let mut parents = Vec::new();
    let mut running = Vec::new();
    let scheduled = Arc::new(std::sync::atomic::AtomicUsize::new(0));
    for _ in 0..ORDINARY_OUTSTANDING {
        f.request.request_id = Uuid::new_v4();
        parents.push(f.task());
        let parent = parents.last().unwrap();
        let read = retain(parent, &runtime, f.lookup()).unwrap();
        let (release, wait) = mpsc::sync_channel(1);
        let count = Arc::clone(&scheduled);
        let reply = read
            .spawn_with(move |run| {
                count.fetch_add(1, Ordering::AcqRel);
                std::thread::Builder::new().spawn(move || {
                    wait.recv_timeout(Duration::from_secs(10)).unwrap();
                    run();
                })
            })
            .unwrap();
        assert!(read.slot.lock().unwrap().handle.is_some());
        assert!(retain(parent, &runtime, f.lookup()).is_err());
        running.push((read, reply, release));
    }
    let refused = retain(parents.last().unwrap(), &runtime, f.lookup()).is_err();
    f.request.request_id = Uuid::new_v4();
    let extra = f.task();
    let other_refused = retain(&extra, &runtime, f.lookup()).is_err();
    let attempts = scheduled.load(Ordering::Acquire);
    for (_, _, release) in &running {
        release.send(()).unwrap();
    }
    for (read, _, _) in &running {
        finished(read);
    }
    for (read, reply, _) in &mut running {
        assert_eq!(read.observe(true).unwrap().joined, Some(true));
        assert!(matches!(poll(reply), Poll::Ready(Err(_))));
    }
    assert!(refused && other_refused);
    assert_eq!(attempts, ORDINARY_OUTSTANDING);
    assert!(extra.inspections.lock().unwrap().is_empty());
    assert_eq!(
        f.activity.lock().unwrap().scm_tasks.len(),
        parents.len() + 1
    );
    assert!(parents
        .iter()
        .all(|p| !p.native.lock().unwrap().preparation_attempted));
    assert!(f.indexed().is_none());
}

#[test]
fn eighth_original_worker_joins_consumed_predecessors_and_keeps_progress_bounded() {
    let mut f = Fixture::new();
    let runtime = f.sources.runtime();
    let mut children = Vec::new();
    // Keep each worker before its read while all seven handles are installed;
    // after release none can free a sibling until its reply is consumed below.
    let mut waiting = Vec::new();
    for _ in 0..ORDINARY_OUTSTANDING {
        f.request.request_id = Uuid::new_v4();
        let parent = f.task();
        let read = retain(&parent, &runtime, f.lookup()).unwrap();
        let (release, wait) = mpsc::sync_channel(1);
        let reply = read
            .spawn_with(|run| {
                std::thread::Builder::new().spawn(move || {
                    wait.recv_timeout(Duration::from_secs(10)).unwrap();
                    run();
                })
            })
            .unwrap();
        waiting.push((read, reply, release));
    }
    for (_, _, release) in &waiting {
        release.send(()).unwrap();
    }
    for (read, _, _) in &waiting {
        finished(read);
    }
    for (read, reply, _) in &mut waiting {
        assert!(matches!(poll(reply), Poll::Ready(Err(_))));
        assert_eq!(read.slot.lock().unwrap().joined, None);
        children.push(Arc::clone(read));
    }
    f.request.request_id = Uuid::new_v4();
    let parent = f.task();
    let eighth = retain(&parent, &runtime, f.lookup()).unwrap();
    // Seven original unjoined handles plus this reservation are charged. No
    // ninth identity can bypass the bound even before the eighth starts.
    assert!(retain(&parent, &runtime, f.lookup()).is_err());
    let original_request = f.request.clone();
    f.request.request_id = Uuid::new_v4();
    let ninth_parent = f.task();
    assert!(retain(&ninth_parent, &runtime, f.lookup()).is_err());
    assert!(ninth_parent.inspections.lock().unwrap().is_empty());
    f.request = original_request;
    let mut reply = eighth.spawn().unwrap();
    finished(&eighth);
    assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
    assert!(children
        .iter()
        .all(|read| read.slot.lock().unwrap().joined == Some(true)));
    let mut prior = eighth;
    // No collector or test join is used to make the repeated IPCs fit. Each
    // retained worker actually joins its consumed predecessor before reading.
    for _ in 0..FAMILY_OUTSTANDING + 3 {
        let read = retain(&parent, &runtime, f.lookup()).unwrap();
        let mut reply = read.spawn().unwrap();
        finished(&read);
        assert!(matches!(poll(&mut reply), Poll::Ready(Err(_))));
        assert_eq!(prior.slot.lock().unwrap().joined, Some(true));
        assert!(parent.inspections.lock().unwrap().len() <= PARENT_OUTSTANDING);
        prior = read;
    }
    assert_eq!(prior.observe(true).unwrap().joined, Some(true));
    assert_eq!(
        f.activity.lock().unwrap().scm_tasks.len(),
        ORDINARY_OUTSTANDING + 2
    );
    assert!(f.indexed().is_none());
}
