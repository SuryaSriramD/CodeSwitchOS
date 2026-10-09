//! The shared fixture supplies original metadata and actual process-local flags;
//! retaining here substitutes for the producer's successful validation only.
//! No provider, positive grant admission, archive evaluation or check is run.
use super::*;
use codeswitch_orchestrator::learning_evaluation::EvaluationArm;
fn broker(f: &Fixture) -> DirectChatBroker {
    DirectChatBroker {
        lifecycle: Arc::clone(&f.chat.lifecycle),
        ..Default::default()
    }
}
#[test]
fn outer_evaluation_stop_skips_unavailable_startup_after_body_loss_and_core_revocation() {
    let f = Fixture::new();
    let (grant, view) = f.historical_evaluation(|_| {});
    let stop = Arc::new(AtomicBool::new(false));
    f.chat
        .lifecycle
        .evaluation_controls
        .retain_arm(&grant, f.identity.conversation_id, &stop)
        .unwrap();
    let broker = broker(&f);
    f.remove_original_body();
    let connection = rusqlite::Connection::open(f.temp.path().join("state.db")).unwrap();
    connection
        .pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    // Deliberately corrupt only this disposable fixture's mutable head. Keep
    // original commands and protected inventory/continuity evidence intact;
    // production foreign-key checks correctly prevent this partial loss.
    connection
        .pragma_update(None, "foreign_keys", false)
        .unwrap();
    assert_eq!(
        connection
            .execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [format!(
                    "project.learning-evaluations.v1.{}",
                    f.identity.project_id
                )],
            )
            .unwrap(),
        1
    );
    drop(connection);
    f.chat.backend.service.begin_execution_lifecycle().unwrap();
    let _service = broker.service.lock().unwrap();
    let _inner = f.chat.inner.lock().unwrap();
    let result: Option<()> = broker.evaluation_stop_before_startup(f.identity.project_id,view.id,&view.review_digest,||panic!("IPC must not read unavailable startup/Core/evaluation/body before the original hit")).unwrap();
    assert!(result.is_none());
    assert!(stop.load(Ordering::Acquire));
}
#[test]
fn outer_stop_mismatch_calls_failed_startup_without_signalling_another_evaluation() {
    let f = Fixture::new();
    let (grant, view) = f.historical_evaluation(|_| {});
    let stop = Arc::new(AtomicBool::new(false));
    f.chat
        .lifecycle
        .evaluation_controls
        .retain_arm(&grant, f.identity.conversation_id, &stop)
        .unwrap();
    let broker = broker(&f);
    for (project, id, digest) in [
        (Uuid::new_v4(), view.id, view.review_digest.clone()),
        (view.project_id, Uuid::new_v4(), view.review_digest.clone()),
        (view.project_id, view.id, "a".repeat(64)),
    ] {
        let mut called = false;
        let result: Result<Option<()>> =
            broker.evaluation_stop_before_startup(project, id, &digest, || {
                called = true;
                Err("startup unavailable".into())
            });
        assert!(result.is_err() && called);
        assert!(!stop.load(Ordering::Acquire));
    }
}
#[test]
fn original_stop_prevents_later_other_arm_and_reviewed_check_registration() {
    let f = Fixture::new();
    let (grant, view) = f.historical_evaluation(|_| {});
    let stop = Arc::new(AtomicBool::new(false));
    let controls = &f.chat.lifecycle.evaluation_controls;
    controls
        .retain_arm(&grant, f.identity.conversation_id, &stop)
        .unwrap();
    let broker = broker(&f);
    let result: Option<()> = broker
        .evaluation_stop_before_startup(view.project_id, view.id, &view.review_digest, || {
            panic!("original hit")
        })
        .unwrap();
    assert!(result.is_none());
    let candidate = f
        .chat
        .backend
        .service
        .evaluation_run_grant(
            &f.chat.backend.session,
            view.project_id,
            view.id,
            EvaluationArm::Candidate,
        )
        .unwrap();
    let second = Arc::new(AtomicBool::new(false));
    assert!(controls
        .retain_arm(&candidate, Uuid::new_v4(), &second)
        .is_err());
    assert!(second.load(Ordering::Acquire));
    let check = Arc::new(AtomicBool::new(false));
    assert!(broker
        .retain_evaluation_check_control(&view, &check)
        .is_err());
    assert!(check.load(Ordering::Acquire));
}
#[test]
fn retained_original_flag_cannot_be_replaced_by_a_reconstructed_grant() {
    let f = Fixture::new();
    let (grant, view) = f.historical_evaluation(|_| {});
    let original = Arc::new(AtomicBool::new(false));
    let controls = &f.chat.lifecycle.evaluation_controls;
    controls
        .retain_arm(&grant, f.identity.conversation_id, &original)
        .unwrap();
    let replacement = Arc::new(AtomicBool::new(false));
    assert!(controls
        .retain_arm(&grant, f.identity.conversation_id, &replacement)
        .is_err());
    let broker = broker(&f);
    let _: Option<()> = broker
        .evaluation_stop_before_startup(view.project_id, view.id, &view.review_digest, || {
            panic!("original")
        })
        .unwrap();
    assert!(original.load(Ordering::Acquire));
    assert!(!replacement.load(Ordering::Acquire));
}
#[test]
fn actual_check_flag_is_selectable_without_original_provider_controls_or_startup() {
    let f = Fixture::new();
    let (_, view) = f.historical_evaluation(|_| {});
    let stop = Arc::new(AtomicBool::new(false));
    let broker = broker(&f);
    broker
        .retain_evaluation_check_control(&view, &stop)
        .unwrap();
    let _: Option<()> = broker
        .evaluation_stop_before_startup(view.project_id, view.id, &view.review_digest, || {
            panic!("original check control")
        })
        .unwrap();
    assert!(stop.load(Ordering::Acquire));
}

#[test]
fn concurrent_second_arm_registration_cannot_escape_an_acknowledged_original_stop() {
    let f = Fixture::new();
    let (grant, view) = f.historical_evaluation(|_| {});
    let original = Arc::new(AtomicBool::new(false));
    f.chat
        .lifecycle
        .evaluation_controls
        .retain_arm(&grant, f.identity.conversation_id, &original)
        .unwrap();
    let candidate = f
        .chat
        .backend
        .service
        .evaluation_run_grant(
            &f.chat.backend.session,
            view.project_id,
            view.id,
            EvaluationArm::Candidate,
        )
        .unwrap();
    let second = Arc::new(AtomicBool::new(false));
    let broker = broker(&f);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|scope| {
        let register = scope.spawn(|| {
            barrier.wait();
            f.chat
                .lifecycle
                .evaluation_controls
                .retain_arm(&candidate, Uuid::new_v4(), &second)
        });
        barrier.wait();
        let result: Option<()> = broker
            .evaluation_stop_before_startup(view.project_id, view.id, &view.review_digest, || {
                panic!("original control")
            })
            .unwrap();
        assert!(result.is_none());
        // Both orderings are legitimate: the original was retained before Stop,
        // or sticky cancellation refused its later registration before effects.
        let _registration = register.join().unwrap();
    });
    assert!(original.load(Ordering::Acquire));
    assert!(second.load(Ordering::Acquire));
}
