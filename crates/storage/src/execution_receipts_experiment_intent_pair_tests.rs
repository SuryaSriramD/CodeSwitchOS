//! Coherent historical recipes and deliberate corruption; no execution owner.
use super::*;

fn index(f: &Fixture) -> ProjectionUpdate {
    ProjectionUpdate {
        key: f.index(),
        expected_revision: 0,
        value: json!({"commandId":f.binding["context"]["request"]["commandId"],"attemptId":f.binding["context"]["request"]["attemptId"],"bindingDigest":f.binding["bindingDigest"]}),
    }
}

fn write_recipe(f: &Fixture, updates: &[ProjectionUpdate]) -> CommandEvidence {
    let value = json!({"revision":1,"phase":"intent","binding":f.binding,"stopRequested":false,"nativeEffectsStarted":false,"userApprovalVerified":false,"executionAvailable":false});
    f.store
        .commit_with_updates(
            &f.key(),
            0,
            &f.command(1),
            &value,
            &[NewEvent::new(
                format!(
                    "application:qualification-experiment-execution-intent:{}",
                    f.experiment
                ),
                "experimentExecutionIntentObserved",
                value.clone(),
            )],
            updates,
            &[
                ProjectionGuard {
                    key: EXECUTION.into(),
                    expected_revision: 1,
                },
                ProjectionGuard {
                    key: format!("qualification.experiment.workspace.v1.{}", f.experiment),
                    expected_revision: 5,
                },
                ProjectionGuard {
                    key: format!("qualification.experiment.configuration.v1.{}", f.experiment),
                    expected_revision: 3,
                },
            ],
        )
        .unwrap();
    f.store
        .load_command_evidence(&f.key(), &f.command(1))
        .unwrap()
        .unwrap()
}

fn pair(f: &Fixture, original: &CommandEvidence) -> Result<Receipt> {
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let result = original_companion::authenticate_intent_one(
        &tx,
        &KEY,
        f.experiment,
        &Projection {
            revision: 1,
            value: original.projection.clone(),
        },
        &mut |_| Ok(()),
    );
    tx.commit().unwrap();
    result
}

#[test]
fn intent_pair_requires_the_exact_mandatory_index_in_a_coherent_original() {
    for damage in 0..3 {
        let f = Fixture::new();
        let mut selected = index(&f);
        if damage == 1 {
            selected.value["attemptId"] = json!(Uuid::new_v4());
        } else if damage == 2 {
            selected.key = format!(
                "qualification.experiment.execution-intent-index.v1.{}",
                Uuid::new_v4()
            );
        }
        let updates = if damage == 0 { vec![] } else { vec![selected] };
        let original = write_recipe(&f, &updates);
        let before = f.count();
        assert!(
            pair(&f, &original).is_err(),
            "coherent wrong index {damage}"
        );
        assert!(f.read(1).is_err());
        assert_eq!(f.count(), before);
    }
}

#[test]
fn intent_pair_rejects_noncanonical_or_mismatched_primary_fields() {
    for damage in 0..5 {
        let mut f = Fixture::new();
        match damage {
            0 => {
                f.binding["context"]["request"]["commandId"] =
                    json!("ABCDEFAB-CDEF-ABCD-EFAB-CDEFABCDEFAB")
            }
            1 => f.binding["context"]["request"]["attemptId"] = json!(Uuid::nil()),
            2 => {
                f.binding["context"]["request"]["attemptId"] =
                    f.binding["context"]["request"]["commandId"].clone()
            }
            3 => f.binding["bindingDigest"] = json!("A".repeat(64)),
            _ => f.binding["context"]["identity"]["experimentId"] = json!(Uuid::new_v4()),
        }
        let original = write_recipe(&f, &[index(&f)]);
        let before = f.count();
        assert!(pair(&f, &original).is_err(), "malformed primary {damage}");
        assert!(f.read(1).is_err());
        assert_eq!(f.count(), before);
    }
}

#[test]
fn intent_pair_does_not_replace_public_index_inventory_relations() {
    let f = Fixture::new();
    let original = f.write(1, true, 5, 3, 0);
    assert!(f.read(1).unwrap().is_some());
    f.corrupt(|c| {
        let resource = InventoryResource {
            kind: InventoryResourceKind::ManagedResource,
            identity: "unexpected-index-resource".into(),
            bytes: None,
        };
        assert_eq!(c.execute(
            "INSERT INTO data_inventory_references(record_kind,record_id,resource_kind,resource_id,reference_json) VALUES('projection',?1,'managedResource',?2,?3)",
            params![f.index(),resource.identity,serde_json::to_string(&resource).unwrap()],
        ).unwrap(), 1);
    });
    let before = f.count();
    // Historical primary/index bytes remain authentic. The independent public
    // relation validation must still refuse the complete fixed original read.
    assert!(pair(&f, &original).is_ok());
    assert!(f.read(1).is_err());
    assert_eq!(f.count(), before);
}

#[test]
fn intent_pair_reauthenticates_the_entire_footprint_after_unrelated_write_damage() {
    let f = Fixture::new();
    let original = write_recipe(
        &f,
        &[
            index(&f),
            ProjectionUpdate {
                key: "zz.intent-unrelated".into(),
                expected_revision: 0,
                value: json!({"retained":true}),
            },
        ],
    );
    assert!(pair(&f, &original).is_ok());
    f.corrupt(|c| {
        let raw: String = c.query_row("SELECT value_json FROM projections WHERE projection_key=?1", [footprint::key(&f.command(1))], |r| r.get(0)).unwrap();
        let value: Value = serde_json::from_str(&raw).unwrap();
        assert_eq!(value["writes"].as_array().unwrap().len(), 3);
        assert_eq!(value["writes"][2]["key"], "zz.intent-unrelated");
        assert_eq!(c.execute(
            "UPDATE projections SET value_json=json_set(value_json,'$.writes[2].afterRevision',0) WHERE projection_key=?1",
            [footprint::key(&f.command(1))],
        ).unwrap(), 1);
    });
    let before = f.count();
    assert!(pair(&f, &original).is_err());
    assert_eq!(f.count(), before);
}

#[test]
fn intent_pair_keeps_derived_index_accounting_and_final_budget_rejection() {
    let f = Fixture::new();
    let original = f.write(1, true, 5, 3, 0);
    let projection = Projection {
        revision: 1,
        value: original.projection,
    };
    let before = f.count();
    let mut c = f.store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut charges = Vec::new();
    let receipt = original_companion::authenticate_intent_one(
        &tx,
        &KEY,
        f.experiment,
        &projection,
        &mut |n| {
            charges.push(n);
            Ok(())
        },
    )
    .unwrap();
    assert_eq!(receipt.original.command_id, f.command(1));
    assert_eq!(charges.last(), Some(&0));
    let mut primary_bytes = 0usize;
    original_companion::authenticate_primary_receipt(
        &tx,
        &KEY,
        &f.key(),
        &f.command(1),
        &projection,
        &mut |n| {
            primary_bytes += n;
            Ok(())
        },
    )
    .unwrap();
    let total = charges.iter().sum::<usize>();
    assert!(total > primary_bytes, "derived index work is charged");
    let limit = primary_bytes.max(total - primary_bytes);
    assert!(limit < total);
    let mut spent = 0usize;
    let bounded = original_companion::authenticate_intent_one(
        &tx,
        &KEY,
        f.experiment,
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
    let mut visited = 0usize;
    let interrupted = original_companion::authenticate_intent_one(
        &tx,
        &KEY,
        f.experiment,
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
    assert!(interrupted.is_err());
    assert_eq!(visited, charges.len());
    tx.commit().unwrap();
    drop(c);
    assert_eq!(f.count(), before);
}
