//! Actual legacy send registers the original control; these fixtures do not
//! manufacture a registry entry or a qualified accepting provider profile.
use super::*;
use crate::direct_chat::original_controls::StopRoute;
fn broker(f: &Fixture) -> DirectChatBroker {
    DirectChatBroker {
        lifecycle: Arc::clone(&f.service.lifecycle),
        ..Default::default()
    }
}
#[test]
fn actual_send_stop_skips_startup_core_body_and_locked_inner_after_revocation() {
    let f = Fixture::held_with_provider_current("hold");
    let conversation = f.start("Original negative control");
    let turn = conversation.turns[0].id.clone();
    f.until(|| f.root.join("owned-pid").exists().then_some(()));
    let stop = f
        .service
        .lifecycle
        .runs
        .lock()
        .unwrap()
        .get(&turn)
        .unwrap()
        .clone();
    f.service
        .backend
        .service
        .begin_execution_lifecycle()
        .unwrap();
    let broker = broker(&f);
    let _broker_lock = broker.service.lock().unwrap();
    let mut inner = f.service.inner.lock().unwrap();
    inner.journal.conversations.clear();
    let request = StopRequest {
        project_id: f.project.clone(),
        conversation_id: conversation.id,
        turn_id: turn,
    };
    let result = broker
        .original_stop_before_startup::<()>(&request, || {
            panic!("original Stop must precede startup/Core/body/Inner")
        })
        .unwrap();
    let StopRoute::Requested(ack) = result else {
        panic!("actual send lost its original control")
    };
    assert!(stop.load(Ordering::Acquire));
    assert_eq!(
        ack.scope.request.to_string(),
        conversation.turns[0].command_id
    );
    assert!(
        inner.journal.conversations.is_empty(),
        "Stop cannot reconstruct history"
    );
    drop(inner);
    f.until(|| (f.service.lifecycle.active.load(Ordering::SeqCst) == 0).then_some(()));
    assert!(matches!(
        broker
            .original_stop_before_startup::<()>(&request, || panic!(
                "returned worker does not retire negative custody"
            ))
            .unwrap(),
        StopRoute::Requested(_)
    ));
}
#[test]
fn actual_send_direct_stop_ignores_terminal_text_and_keeps_native_owner_until_cleanup() {
    let f = Fixture::held_with_provider_current("hold");
    let conversation = f.start("Original terminal body is not settlement");
    f.until(|| f.root.join("owned-pid").exists().then_some(()));
    let turn = &conversation.turns[0];
    let stop = f
        .service
        .lifecycle
        .runs
        .lock()
        .unwrap()
        .get(&turn.id)
        .unwrap()
        .clone();
    {
        let mut inner = f.service.inner.lock().unwrap();
        inner
            .journal
            .conversations
            .iter_mut()
            .find(|c| c.id == conversation.id)
            .unwrap()
            .turns[0]
            .phase = Phase::Completed;
    }
    let reply = f
        .service
        .stop(StopRequest {
            project_id: f.project.clone(),
            conversation_id: conversation.id.clone(),
            turn_id: turn.id.clone(),
        })
        .unwrap();
    assert!(stop.load(Ordering::Acquire));
    assert!(
        reply.conversation.is_none(),
        "requested-only reply cannot report body settlement"
    );
    let wire = serde_json::to_value(reply).unwrap();
    assert_eq!(wire["viewState"]["active"]["state"], "held");
    assert_eq!(wire["viewState"]["originalControl"]["stopRequested"], true);
    f.until(|| (f.service.lifecycle.active.load(Ordering::SeqCst) == 0).then_some(()));
    assert!(f
        .service
        .lifecycle
        .original_controls
        .request(&StopRequest {
            project_id: f.project.clone(),
            conversation_id: conversation.id,
            turn_id: turn.id.clone()
        })
        .unwrap()
        .is_some());
}
