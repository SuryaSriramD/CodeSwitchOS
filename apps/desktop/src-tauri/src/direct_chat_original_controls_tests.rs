use super::*;
fn original() -> (OriginalScope, Arc<AtomicBool>) {
    (
        OriginalScope {
            project: Uuid::new_v4(),
            conversation: Uuid::new_v4(),
            turn: Uuid::new_v4(),
            request: Uuid::new_v4(),
            provider: ChatProvider::Codex,
        },
        Arc::new(AtomicBool::new(false)),
    )
}
fn request(scope: OriginalScope) -> StopRequest {
    StopRequest {
        project_id: scope.project.to_string(),
        conversation_id: scope.conversation.to_string(),
        turn_id: scope.turn.to_string(),
    }
}
fn child(parent: OriginalScope) -> (OriginalScope, Arc<AtomicBool>, parallel::PeerOrigin) {
    let (mut scope, stop) = original();
    scope.project = parent.project;
    let origin = parallel::PeerOrigin {
        project_id: parent.project,
        parent_run_id: parent.turn,
        task_id: Uuid::new_v4(),
        run_id: scope.turn,
        depends_on: vec![],
    };
    (scope, stop, origin)
}
#[test]
fn exact_original_survives_caller_drop_and_cannot_be_replaced_by_equal_ids() {
    let controls = OriginalControls::default();
    let (scope, stop) = original();
    controls.retain(scope, &stop, None).unwrap();
    controls.retain(scope, &stop, None).unwrap();
    let replacement = Arc::new(AtomicBool::new(false));
    assert!(controls.retain(scope, &replacement, None).is_err());
    let weak = Arc::downgrade(&stop);
    drop(stop);
    let ack = controls.request(&request(scope)).unwrap().unwrap();
    assert!(ack.scope == scope);
    assert!(weak.upgrade().unwrap().load(Ordering::Acquire));
    assert!(!replacement.load(Ordering::Acquire));
    assert_eq!(controls.state.lock().unwrap().originals.len(), 1);
}
#[test]
fn foreign_scope_and_reused_request_never_signal_or_replace_original() {
    let controls = OriginalControls::default();
    let (scope, stop) = original();
    controls.retain(scope, &stop, None).unwrap();
    for foreign in [
        OriginalScope {
            project: Uuid::new_v4(),
            ..scope
        },
        OriginalScope {
            conversation: Uuid::new_v4(),
            ..scope
        },
    ] {
        assert!(controls.request(&request(foreign)).is_err());
    }
    assert!(controls
        .request(&request(OriginalScope {
            turn: Uuid::new_v4(),
            ..scope
        }))
        .unwrap()
        .is_none());
    assert!(!stop.load(Ordering::Acquire));
    assert!(controls
        .retain(
            OriginalScope {
                turn: Uuid::new_v4(),
                ..scope
            },
            &Arc::new(AtomicBool::new(false)),
            None
        )
        .is_err());
}
#[test]
fn parent_stop_signals_exact_transitive_helpers_and_latches_late_registration() {
    let controls = OriginalControls::default();
    let (parent, a) = original();
    let (unrelated, other) = original();
    controls.retain(parent, &a, None).unwrap();
    controls.retain(unrelated, &other, None).unwrap();
    let (child, b, origin) = child(parent);
    controls.retain(child, &b, Some((&origin, &a))).unwrap();
    let (grand, c, origin2) = self::child(child);
    controls.retain(grand, &c, Some((&origin2, &b))).unwrap();
    controls.request(&request(parent)).unwrap().unwrap();
    assert!(a.load(Ordering::Acquire) && b.load(Ordering::Acquire) && c.load(Ordering::Acquire));
    assert!(!other.load(Ordering::Acquire));
    let (late, flag, late_origin) = self::child(parent);
    assert!(controls
        .retain(late, &flag, Some((&late_origin, &a)))
        .is_err());
    assert!(flag.load(Ordering::Acquire));
    assert!(!controls
        .state
        .lock()
        .unwrap()
        .originals
        .contains_key(&late.turn));
}
#[test]
fn helper_relation_requires_exact_retained_parent_allocation_and_project() {
    let controls = OriginalControls::default();
    let (parent, stop) = original();
    controls.retain(parent, &stop, None).unwrap();
    let (scope, child, origin) = child(parent);
    let replacement = Arc::new(AtomicBool::new(false));
    assert!(controls
        .retain(scope, &child, Some((&origin, &replacement)))
        .is_err());
    assert!(controls
        .retain(
            OriginalScope {
                project: Uuid::new_v4(),
                ..scope
            },
            &child,
            Some((&origin, &stop))
        )
        .is_err());
    assert_eq!(controls.state.lock().unwrap().originals.len(), 1);
    assert!(!child.load(Ordering::Acquire));
}
#[test]
fn concurrent_stop_and_child_registration_cannot_lose_cancellation() {
    let controls = OriginalControls::default();
    let (parent, stop) = original();
    controls.retain(parent, &stop, None).unwrap();
    let (scope, child, origin) = child(parent);
    let barrier = std::sync::Barrier::new(2);
    std::thread::scope(|threads| {
        let register = threads.spawn(|| {
            barrier.wait();
            controls.retain(scope, &child, Some((&origin, &stop)))
        });
        barrier.wait();
        controls.request(&request(parent)).unwrap().unwrap();
        let _result = register.join().unwrap();
    });
    assert!(stop.load(Ordering::Acquire) && child.load(Ordering::Acquire));
}
#[test]
fn shutdown_and_full_capacity_preserve_old_controls_without_accepting_replacement() {
    let controls = OriginalControls::default();
    let (first, stop) = original();
    controls.retain(first, &stop, None).unwrap();
    for _ in 1..MAX_ORIGINAL_CONTROLS {
        let (scope, flag) = original();
        controls.retain(scope, &flag, None).unwrap();
    }
    let (overflow, flag) = original();
    assert!(controls.retain(overflow, &flag, None).is_err());
    assert_eq!(
        controls.state.lock().unwrap().originals.len(),
        MAX_ORIGINAL_CONTROLS
    );
    controls.request(&request(first)).unwrap().unwrap();
    assert!(stop.load(Ordering::Acquire));
    controls.shutdown();
    assert!(controls.retain(overflow, &flag, None).is_err());
    assert!(flag.load(Ordering::Acquire));
}
#[test]
fn requested_wire_has_only_held_identity_and_no_synthetic_history_or_settlement() {
    let controls = OriginalControls::default();
    let (scope, stop) = original();
    controls.retain(scope, &stop, None).unwrap();
    let ack = controls.request(&request(scope)).unwrap().unwrap();
    let status = archive_codec::wire::native_stop_requested(ack).unwrap();
    assert!(status.conversation.is_none());
    let value = serde_json::to_value(status).unwrap();
    assert_eq!(value["viewState"]["active"]["state"], "held");
    assert_eq!(
        value["viewState"]["active"]["request"]["commandId"],
        scope.request.to_string()
    );
    assert_eq!(value["viewState"]["originalControl"]["stopRequested"], true);
    assert_eq!(value["viewState"]["originalControl"]["canReply"], false);
    assert_eq!(value["viewState"]["history"]["state"], "recoveryRequired");
    assert_eq!(value["viewState"]["latest"]["state"], "recoveryRequired");
}
