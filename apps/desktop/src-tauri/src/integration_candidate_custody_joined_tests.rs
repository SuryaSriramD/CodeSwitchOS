//! Uses the enclosing genuine project/baseline/jobs/artifact fixture. Synthetic
//! volume backends remain explicit; no provider/process or application runs.
use super::*;
use crate::{
    application_lock::ApplicationOwnership,
    integration_candidates::custody,
    native_activity::{candidate_task, NativeActivity},
};
fn runtime(f: &Fixture) -> (Arc<Mutex<crate::DesktopRuntime>>, ApplicationOwnership) {
    let owner = ApplicationOwnership {
        base: codeswitch_storage::RetainedApplicationLock::acquire(
            f._temp.path().canonicalize().unwrap(),
        )
        .unwrap(),
        selected: None,
    };
    let runtime = f.runtime();
    runtime.lock().unwrap()._application_lock = owner.lease().unwrap();
    (runtime, owner)
}
fn shed(activity: &Arc<NativeActivity>, request: &custody::Request) -> candidate_task::TaskView {
    let end = Instant::now() + Duration::from_secs(30);
    loop {
        if let Ok(Some(view)) = candidate_task::refresh(activity, request) {
            if view.heavy_resources_shed {
                return view;
            }
        }
        assert!(
            Instant::now() < end,
            "original synchronous owner did not complete and shed"
        );
        std::thread::sleep(Duration::from_millis(5));
    }
}
#[test]
fn actual_saved_review_joins_all_original_timers_and_keeps_occupied_request_after_shedding() {
    let f = Fixture::new();
    let r = candidate(&f);
    let (runtime, _owner) = runtime(&f);
    let (p, _shutdown) = parent();
    let activity = NativeActivity::new();
    let _lost = custody::review(&activity, &p, r.clone(), || Ok(Arc::clone(&runtime))).unwrap();
    let completed = wait_until(&p, &r, |v| !v.owner_retained);
    assert_eq!(completed.phase, OperationPhase::Ready);
    let original = custody::Request::Review(r.clone());
    let observed = shed(&activity, &original);
    assert_eq!(observed.joined, Some(true));
    let duplicate = custody::review(&activity, &p, r.clone(), || {
        panic!("completed original must not extract/recreate owners")
    })
    .unwrap();
    assert_eq!(
        duplicate.receipt.unwrap().source.command_id,
        completed.receipt.unwrap().source.command_id
    );
    let mut wrong = r;
    wrong.expected_merge_digest = "b".repeat(64);
    assert!(custody::review(&activity, &p, wrong, || panic!("wrong original")).is_err());
    assert_eq!(
        activity
            .collect()
            .unwrap()
            .observe_candidate_tasks()
            .unwrap()
            .owners()
            .count(),
        1
    );
}
#[test]
fn actual_candidate_publication_sheds_only_joined_heavy_resources_not_original_identity() {
    let f = Fixture::new();
    let review = candidate(&f);
    let page = f
        .service
        .integration_candidates()
        .list(&f.session, review.project_id, None, 0, 16)
        .unwrap();
    let mut r = page.items[0].record.request.clone();
    r.command_id = Uuid::new_v4();
    let (runtime, _owner) = runtime(&f);
    let (p, _shutdown) = parent();
    let activity = NativeActivity::new();
    custody::create(&activity, &p, r.clone(), || Ok(Arc::clone(&runtime))).unwrap();
    let view = shed(&activity, &custody::Request::Candidate(Box::new(r.clone())));
    assert!(view.returned && view.joined == Some(true));
    let receipt = f
        .service
        .integration_candidates()
        .receipt(&f.session, &r)
        .unwrap()
        .unwrap();
    let duplicate =
        custody::create(&activity, &p, r.clone(), || panic!("no recreated owner")).unwrap();
    assert_eq!(
        duplicate.receipt.unwrap().source.command_id,
        receipt.source.command_id
    );
    assert!(p.control(&r, false).is_err());
}
#[test]
fn saved_phase_with_damaged_original_receipt_cannot_shed_or_restart() {
    let f = Fixture::new();
    let r = candidate(&f);
    let (runtime, _owner) = runtime(&f);
    let (p, _shutdown) = parent();
    let activity = NativeActivity::new();
    custody::review(&activity, &p, r.clone(), || Ok(Arc::clone(&runtime))).unwrap();
    assert_eq!(
        wait_until(&p, &r, |v| !v.owner_retained).phase,
        OperationPhase::Ready
    );
    let sql = rusqlite::Connection::open(f._temp.path().join("store.db")).unwrap();
    sql.pragma_update(None, "key", format!("x'{}'", "13".repeat(32)))
        .unwrap();
    sql.pragma_update(None, "foreign_keys", false).unwrap();
    let key = format!(
        "integration.application.review.v1.{}.{}",
        r.project_id, r.command_id
    );
    assert_eq!(
        sql.execute("DELETE FROM projections WHERE projection_key=?1", [key])
            .unwrap(),
        1
    );
    drop(sql);
    let end = Instant::now() + Duration::from_secs(5);
    let original = custody::Request::Review(r.clone());
    while candidate_task::refresh(&activity, &original).is_ok() {
        assert!(Instant::now() < end);
        std::thread::yield_now();
    }
    assert!(custody::review(&activity, &p, r.clone(), || panic!(
        "damaged original never becomes absence"
    ))
    .is_err());
    assert!(candidate_task::cancel(&activity, &original).unwrap());
    assert!(activity
        .collect()
        .unwrap()
        .observe_candidate_tasks()
        .is_err());
}
