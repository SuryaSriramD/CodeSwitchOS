use super::*;
fn source() -> (Uuid, Uuid, String) {
    (Uuid::new_v4(), Uuid::new_v4(), "a".repeat(64))
}
fn retained(controls: &EvaluationControls, selector: &Key) -> Arc<AtomicBool> {
    let stop = Arc::new(AtomicBool::new(false));
    slot(&mut controls.originals.lock().unwrap(), selector.clone())
        .unwrap()
        .arms
        .insert(
            0,
            Arm {
                conversation: Uuid::new_v4(),
                turn: Uuid::new_v4(),
                request: Uuid::new_v4(),
                stop: Arc::clone(&stop),
            },
        );
    stop
}
#[test]
fn only_exact_process_local_evaluation_review_selects_a_signal() {
    let controls = EvaluationControls::default();
    let selector = source();
    let stop = retained(&controls, &selector);
    for wrong in [
        (Uuid::new_v4(), selector.1, selector.2.clone()),
        (selector.0, Uuid::new_v4(), selector.2.clone()),
        (selector.0, selector.1, "b".repeat(64)),
    ] {
        assert!(!controls.request(wrong.0, wrong.1, &wrong.2).unwrap());
    }
    assert!(!stop.load(Ordering::Acquire));
    assert!(controls
        .request(selector.0, selector.1, &selector.2)
        .unwrap());
    assert!(stop.load(Ordering::Acquire));
    assert!(controls
        .request(selector.0, selector.1, &selector.2)
        .unwrap());
}
#[test]
fn matching_stop_signals_every_retained_arm_and_reviewed_check() {
    let controls = EvaluationControls::default();
    let selector = source();
    let first = retained(&controls, &selector);
    let second = Arc::new(AtomicBool::new(false));
    let check = Arc::new(AtomicBool::new(false));
    {
        let mut originals = controls.originals.lock().unwrap();
        let original = originals.get_mut(&selector).unwrap();
        original.arms.insert(
            1,
            Arm {
                conversation: Uuid::new_v4(),
                turn: Uuid::new_v4(),
                request: Uuid::new_v4(),
                stop: Arc::clone(&second),
            },
        );
        original.checks = Some(Arc::clone(&check));
    }
    assert!(controls
        .request(selector.0, selector.1, &selector.2)
        .unwrap());
    for signal in [first, second, check] {
        assert!(signal.load(Ordering::Acquire));
    }
    assert!(controls.originals.lock().unwrap()[&selector].cancelled);
}
#[test]
fn restart_missing_and_malformed_selectors_never_recreate_an_original() {
    let controls = EvaluationControls::default();
    let selector = source();
    assert!(!controls
        .request(selector.0, selector.1, &selector.2)
        .unwrap());
    for digest in ["", "ABC", &"A".repeat(64)] {
        assert!(controls.request(selector.0, selector.1, digest).is_err());
    }
    assert!(controls.originals.lock().unwrap().is_empty());
}
#[test]
fn full_registry_refuses_new_entry_without_eviction_or_replacing_original_signals() {
    let controls = EvaluationControls::default();
    let mut retained_signals = vec![];
    for _ in 0..MAX_ORIGINAL_EVALUATIONS {
        let selector = source();
        retained_signals.push((selector.clone(), retained(&controls, &selector)));
    }
    assert!(slot(&mut controls.originals.lock().unwrap(), source()).is_err());
    assert_eq!(
        controls.originals.lock().unwrap().len(),
        MAX_ORIGINAL_EVALUATIONS
    );
    controls.shutdown();
    for (selector, stop) in retained_signals {
        assert!(stop.load(Ordering::Acquire));
        assert!(controls
            .request(selector.0, selector.1, &selector.2)
            .unwrap());
    }
}
