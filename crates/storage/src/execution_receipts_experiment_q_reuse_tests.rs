//! Uses the existing fixed historical recipe fixture, without native authority.
use super::*;
use std::collections::BTreeMap;

#[derive(Clone, Copy)]
enum Read {
    Intent,
    Positive,
    Restricted,
}

fn read(fixture: &Fixture, reader: Read) -> Result<Option<CommandEvidence>> {
    match reader {
        Read::Intent => fixture
            .store
            .read_native_experiment_execution_intent_original(fixture.experiment, 1),
        Read::Positive => fixture
            .store
            .read_native_experiment_positive_control_original(fixture.experiment, 2),
        Read::Restricted => fixture.read(2),
    }
}

#[test]
fn q_reuse_is_local_and_next_fixed_read_authenticates_every_dependency_again() {
    let f = Fixture::new();
    f.write(1, true, true);
    f.write(2, true, true);
    let intent = receipt_command(&format!("experiment-execution-intent:{}:1", f.experiment));
    let positive = receipt_command(&format!("experiment-positive-control:{}:2", f.experiment));
    let restricted = receipt_command(&f.command(2));
    let before = f.count();
    let cases = [
        // Intent one's complete proof checks both primary and mandatory index.
        (Read::Intent, BTreeMap::from([(intent.clone(), 1)])),
        (
            Read::Positive,
            BTreeMap::from([(positive.clone(), 1), (intent.clone(), 1)]),
        ),
        (
            Read::Restricted,
            // Positive and restricted use the same freshly read intent pair.
            BTreeMap::from([(restricted, 1), (positive, 1), (intent, 1)]),
        ),
    ];
    for (reader, expected_counts) in cases {
        let expected = read(&f, reader).unwrap().unwrap();
        for _ in 0..2 {
            let (result, counts) = original_companion::q_read_counts::capture(|| read(&f, reader));
            assert_eq!(result.unwrap(), Some(expected.clone()));
            assert_eq!(counts, expected_counts);
        }
    }
    assert_eq!(f.count(), before);
}

#[test]
fn next_fixed_read_refuses_changed_primary_or_standalone_positive_intent_q() {
    for (reader, family) in [
        (Read::Intent, "execution-intent"),
        (Read::Positive, "positive-control"),
        (Read::Restricted, "restricted-canary"),
        (Read::Positive, "execution-intent"),
        (Read::Restricted, "execution-intent"),
        (Read::Restricted, "positive-control"),
    ] {
        let f = Fixture::new();
        f.write(1, true, true);
        f.write(2, true, true);
        assert!(read(&f, reader).unwrap().is_some());
        let revision = if family == "execution-intent" { 1 } else { 2 };
        let q = receipt_command(&format!("experiment-{family}:{}:{revision}", f.experiment));
        f.corrupt(|c| {
            assert_eq!(
                c.execute(
                    "UPDATE commands SET projection_json='{}' WHERE command_id=?1",
                    [&q],
                )
                .unwrap(),
                1
            );
        });
        let before = f.count();
        assert!(read(&f, reader).is_err(), "changed {family} Q");
        assert_eq!(f.count(), before);
    }
}

#[test]
fn authenticated_q_is_not_returned_after_terminal_or_byte_budget_rejection() {
    let f = Fixture::new();
    f.write(1, true, true);
    let original = f.write(2, true, true);
    let projection = Projection {
        revision: 2,
        value: original.projection,
    };
    let before = f.count();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut charges = Vec::new();
    let receipt = original_companion::authenticate_primary_receipt(
        &tx,
        &KEY,
        &f.key(),
        &f.command(2),
        &projection,
        &mut |n| {
            charges.push(n);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(receipt.original.command_id, f.command(2));
    assert_eq!(charges.last(), Some(&0));
    let mut visited = 0;
    let terminal = original_companion::authenticate_primary_receipt(
        &tx,
        &KEY,
        &f.key(),
        &f.command(2),
        &projection,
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
    assert!(terminal.is_err());
    assert_eq!(visited, charges.len());
    let limit = charges.iter().sum::<usize>() - 1;
    let mut spent = 0usize;
    let bounded = original_companion::authenticate_primary_receipt(
        &tx,
        &KEY,
        &f.key(),
        &f.command(2),
        &projection,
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
    tx.commit().unwrap();
    drop(c);
    assert_eq!(f.count(), before);
}
