//! Fixed historical dependency evidence only; no native execution authority.
use super::*;

#[test]
fn restricted_dependency_pair_keeps_all_restricted_intent_links() {
    for changed in 0..5 {
        let mut f = Fixture::new();
        match changed {
            0 => f.binding["intentSource"]["eventId"] = json!(Uuid::new_v4()),
            1 => f.binding["identity"]["coreInstance"] = json!(Uuid::new_v4()),
            2 => f.binding["restrictedLaunchSha256"] = json!("0".repeat(64)),
            3 => f.binding["authorityDigest"] = json!("0".repeat(64)),
            _ => f.binding["request"]["expectedIntentDigest"] = json!("0".repeat(64)),
        }
        f.write(1, true, true);
        let before = f.count();
        // The dependency remains fully authentic; only its link from this
        // authentic restricted original is wrong and must still be rejected.
        assert!(f
            .store
            .read_native_experiment_positive_control_original(f.experiment, 2)
            .unwrap()
            .is_some());
        assert!(f.read(1).is_err(), "changed restricted link {changed}");
        assert_eq!(f.count(), before);
    }
}

#[test]
fn restricted_dependency_pair_refuses_missing_original_after_a_successful_read() {
    for (family, revision) in [("execution-intent", 1), ("positive-control", 2)] {
        let f = Fixture::new();
        f.write(1, true, true);
        assert!(f.read(1).unwrap().is_some());
        let command = format!("experiment-{family}:{}:{revision}", f.experiment);
        f.corrupt(|c| {
            // Existing disposable corruption connection disables FK checks;
            // only the public original is removed, retaining protected proof.
            assert_eq!(
                c.execute("DELETE FROM commands WHERE command_id=?1", [&command])
                    .unwrap(),
                1
            );
        });
        let before = f.count();
        assert!(f.read(1).is_err(), "missing {family}");
        assert_eq!(f.count(), before);
    }
}

#[test]
fn restricted_dependency_pair_uses_one_aggregate_budget_and_final_interruption_check() {
    let f = Fixture::new();
    let expected_intent = f
        .store
        .read_native_experiment_execution_intent_original(f.experiment, 1)
        .unwrap()
        .unwrap();
    let expected_positive = f
        .store
        .read_native_experiment_positive_control_original(f.experiment, 2)
        .unwrap()
        .unwrap();
    let before = f.count();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut charges = Vec::new();
    let pair = super::super::super::positive::read_restricted_dependencies(
        &tx,
        &KEY,
        f.experiment,
        &mut |n| {
            charges.push(n);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(pair, (expected_intent.clone(), expected_positive));
    assert_eq!(charges.last(), Some(&0));
    let mut intent_bytes = 0usize;
    let intent = super::super::super::intent::read_original(&tx, &KEY, f.experiment, 1, &mut |n| {
        intent_bytes += n;
        Ok(())
    })
    .unwrap()
    .unwrap();
    assert_eq!(intent, expected_intent);
    let total = charges.iter().sum::<usize>();
    assert!(total > intent_bytes);
    // Each portion fits on its own. Their shared aggregate must still refuse.
    let limit = intent_bytes.max(total - intent_bytes);
    assert!(limit < total);
    let mut spent = 0usize;
    let bounded = super::super::super::positive::read_restricted_dependencies(
        &tx,
        &KEY,
        f.experiment,
        &mut |n| {
            spent += n;
            if spent > limit {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        },
    );
    assert!(bounded.is_err());
    assert!(spent > limit);
    let mut visited = 0usize;
    let interrupted = super::super::super::positive::read_restricted_dependencies(
        &tx,
        &KEY,
        f.experiment,
        &mut |n| {
            assert_eq!(n, charges[visited]);
            visited += 1;
            if visited == charges.len() {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        },
    );
    assert!(interrupted.is_err());
    assert_eq!(visited, charges.len());
    tx.commit().unwrap();
    drop(c);
    assert_eq!(f.count(), before);
}
