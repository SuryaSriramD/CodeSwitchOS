use super::*;
fn companions() -> Vec<ProjectionUpdate> {
    vec![
        ProjectionUpdate {
            key: "workspace.private-route".into(),
            expected_revision: 0,
            value: json!({"root":"/private/project/content"}),
        },
        ProjectionUpdate {
            key: "worker.execution.private-id".into(),
            expected_revision: 0,
            value: json!({"original":"opaque"}),
        },
    ]
}
#[test]
fn generic_other_primary_lost_companion_heads_remain_in_exact_original_footprint() {
    let (_dir, store) = fixture();
    let updates = companions();
    let first = store
        .commit_with_updates(
            "unrelated-primary",
            0,
            "cross-domain-original",
            &json!({"receipt":true}),
            &[],
            &updates,
            &[],
        )
        .unwrap();
    let original_row = original(&store.lock().unwrap(), "cross-domain-original")
        .unwrap()
        .unwrap();
    {
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", "OFF").unwrap();
        for update in &updates {
            c.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                [&update.key],
            )
            .unwrap();
            c.execute("DELETE FROM data_inventory_records WHERE record_kind='projection' AND record_id=?1",[&update.key]).unwrap();
        }
    }
    let capture = observe(&store);
    assert_eq!(
        capture.classification(),
        ExecutionContinuityClassification::FreshComplete
    );
    let original = capture.transitions()[0].original();
    assert_eq!(original.result(), &first);
    let writes = original.projection_writes();
    assert_eq!(writes.len(), 3);
    assert!(writes.windows(2).all(|pair| pair[0].key() < pair[1].key()));
    assert_eq!(writes.iter().filter(|w| w.is_primary()).count(), 1);
    for update in &updates {
        let write = writes.iter().find(|w| w.key() == update.key).unwrap();
        assert!(!write.is_primary());
        assert_eq!(write.before_revision(), 0);
        assert_eq!(write.after_revision(), 1);
        assert!(write
            .matches_after(&Projection {
                revision: 1,
                value: update.value.clone()
            })
            .unwrap());
        assert!(!write
            .matches_after(&Projection {
                revision: 2,
                value: update.value.clone()
            })
            .unwrap());
        assert!(!write
            .matches_after(&Projection {
                revision: 1,
                value: json!({"different":true})
            })
            .unwrap());
    }
    // FreshComplete means intact original history; it does not bless current
    // missing heads. The native per-domain union can now see these lost writes.
    let recovered = store
        .commit_with_updates(
            "unrelated-primary",
            0,
            "cross-domain-original",
            &json!({"receipt":true}),
            &[],
            &updates,
            &[],
        )
        .unwrap();
    assert!(recovered.duplicate);
    assert_eq!(
        super::original(&store.lock().unwrap(), "cross-domain-original")
            .unwrap()
            .unwrap(),
        original_row
    );
    for update in &updates {
        assert!(store.load_projection(&update.key).unwrap().is_none());
    }
}
#[test]
fn private_routing_source_is_bound_without_copying_key_names_or_values_into_q() {
    let (_dir, store) = fixture();
    let updates = companions();
    store
        .commit_with_updates(
            "notes",
            0,
            "private-routing",
            &json!({}),
            &[],
            &updates,
            &[],
        )
        .unwrap();
    let c = store.lock().unwrap();
    let q = original(&c, &receipt_command("private-routing"))
        .unwrap()
        .unwrap();
    assert!(!q.projection_json.contains("workspace.private-route"));
    assert!(!q.projection_json.contains("/private/project/content"));
    let source = original(&c, &footprint::command("private-routing"))
        .unwrap()
        .unwrap();
    assert!(source.projection_json.contains("workspace.private-route"));
    assert!(!source.projection_json.contains("/private/project/content"));
    assert!(source
        .projection_json
        .contains("applicationSharedRoutingUnresolved"));
}
#[test]
fn missing_footprint_is_never_complete_and_original_duplicate_never_regenerates_it() {
    for missing in ["projection", "original", "all"] {
        let (_dir, store) = fixture();
        store
            .commit("notes", 0, "original", &json!({}), &[])
            .unwrap();
        {
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            if missing != "original" {
                c.execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [footprint::key("original")],
                )
                .unwrap();
            }
            if missing != "projection" {
                forget_command(&c, &footprint::command("original"));
            }
        }
        let gate = store.dispatch_guard().unwrap();
        let capture = store.observe_execution_continuity(&gate);
        assert!(
            capture.is_err()
                || capture.unwrap().classification()
                    != ExecutionContinuityClassification::FreshComplete
        );
        drop(gate);
        let before = count(&store, "commands");
        assert!(store
            .commit("notes", 0, "original", &json!({}), &[])
            .is_err());
        assert_eq!(count(&store, "commands"), before);
    }
}
#[test]
fn tampered_private_footprint_and_changed_requested_companion_are_refused() {
    let (_dir, store) = fixture();
    let updates = companions();
    store
        .commit_with_updates("notes", 0, "original", &json!({}), &[], &updates, &[])
        .unwrap();
    let mut changed = updates.clone();
    changed[0].value = json!({"changed":true});
    assert!(matches!(
        store.commit_with_updates("notes", 0, "original", &json!({}), &[], &changed, &[]),
        Err(Error::IdempotencyConflict)
    ));
    let capture = observe(&store);
    store.lock().unwrap().execute("UPDATE projections SET value_json=json_set(value_json,'$.writes[0].valueDigest',?1) WHERE projection_key=?2",params!["a".repeat(64),footprint::key("original")]).unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .validate_execution_continuity(&gate, &capture)
        .is_err());
    drop(gate);
    assert!(store
        .commit_with_updates("notes", 0, "original", &json!({}), &[], &updates, &[])
        .is_err());
}
#[test]
fn source_only_survivor_cannot_be_reused_after_original_and_q_loss() {
    let (_dir, store) = fixture();
    store
        .commit("notes", 0, "original", &json!({}), &[])
        .unwrap();
    {
        let c = store.lock().unwrap();
        forget_command(&c, "original");
        forget_command(&c, &receipt_command("original"));
        c.execute(
            "DELETE FROM projections WHERE projection_key IN ('notes',?1)",
            [HEAD],
        )
        .unwrap();
    }
    let before = count(&store, "commands");
    assert!(store
        .commit("notes", 0, "original", &json!({}), &[])
        .is_err());
    assert_eq!(count(&store, "commands"), before);
}
#[test]
fn footprint_failure_rolls_back_primary_companions_and_q_together() {
    let (_dir, store) = fixture();
    let before = continuity_row_counts(&store);
    let updates = companions();
    let mut c = store.lock().unwrap();
    let tx = c.transaction().unwrap();
    let value = json!({});
    let p = PreparedCommit::new("notes", 0, "fault", &value, &[], &updates, &[], None, 0).unwrap();
    install_private_projection_fault(&tx, &footprint::key("fault"));
    let mut stages = 0;
    assert_private_projection_fault(p.apply(&tx, &KEY, &mut |boundary| {
        if boundary == observation::CommitBoundary::ProjectionStaged {
            stages += 1;
        }
        Ok(())
    }));
    assert_eq!(stages, 1 + updates.len());
    assert!(original(&tx, "fault").unwrap().is_some());
    for update in &updates {
        let staged: bool = tx
            .query_row(
                "SELECT EXISTS(SELECT 1 FROM projections WHERE projection_key=?1)",
                [&update.key],
                |r| r.get(0),
            )
            .unwrap();
        assert!(staged);
    }
    assert!(original(&tx, &footprint::command("fault"))
        .unwrap()
        .is_none());
    assert!(original(&tx, &receipt_command("fault")).unwrap().is_none());
    drop(tx);
    drop(c);
    assert_eq!(count(&store, "commands"), 1);
    assert_eq!(count(&store, "projections"), 1);
    assert_eq!(continuity_row_counts(&store), before);
    assert!(observe(&store).transitions().is_empty());
    assert_no_private_projection_fault(&store.lock().unwrap());
    assert!(
        !store
            .commit_with_updates("notes", 0, "fault", &value, &[], &updates, &[])
            .unwrap()
            .duplicate
    );
    let saved = observe(&store);
    assert_eq!(saved.transitions().len(), 1);
    assert_eq!(
        saved.transitions()[0].original().projection_writes().len(),
        1 + updates.len()
    );
}
#[test]
fn bounded_wide_unchanged_footprint_is_quoted_and_overwide_refuses_without_writes() {
    let (_dir, store) = fixture();
    let value = json!({});
    let updates = (0..MAX_DEPENDENT_PROJECTIONS - 2)
        .map(|i| ProjectionUpdate {
            key: format!("companion-{i:03}"),
            expected_revision: 0,
            value: json!({"n":i}),
        })
        .collect::<Vec<_>>();
    store
        .commit_with_updates("wide", 0, "within", &value, &[], &updates, &[])
        .unwrap();
    let capture = observe(&store);
    assert_eq!(
        capture.transitions()[0]
            .original()
            .projection_writes()
            .len(),
        updates.len() + 1
    );
    let (_dir2, second) = fixture();
    let mut too_wide = updates;
    too_wide.push(ProjectionUpdate {
        key: "extra".into(),
        expected_revision: 0,
        value: json!({}),
    });
    assert!(matches!(
        second.commit_with_updates("wide", 0, "over", &value, &[], &too_wide, &[]),
        Err(Error::InvalidInput)
    ));
    assert_eq!(count(&second, "commands"), 1);
}

#[test]
fn multi_original_bound_counts_distinct_private_sources_and_shared_q_head() {
    let value = json!({});
    let parent = PreparedCommit::new("root", 0, "root", &value, &[], &[], &[], None, 0).unwrap();
    let names = (0..31).map(|i| format!("page-{i:02}")).collect::<Vec<_>>();
    let pages = names
        .iter()
        .map(|name| PreparedCommit::new(name, 0, name, &value, &[], &[], &[], None, 0).unwrap())
        .collect::<Vec<_>>();
    // 31 extra primaries + 32 distinct private footprints + one shared Q head.
    parent
        .check_batch_dependencies(&pages.iter().collect::<Vec<_>>())
        .unwrap();
    let checkpoint = PreparedCommit::new(
        "checkpoint",
        0,
        "checkpoint",
        &value,
        &[],
        &[],
        &[],
        None,
        0,
    )
    .unwrap();
    assert!(matches!(
        parent.check_batch_dependencies(
            &pages
                .iter()
                .chain(std::iter::once(&checkpoint))
                .collect::<Vec<_>>()
        ),
        Err(Error::InvalidInput)
    ));
    // Changed originals additionally publish a distinct private EXEC snapshot.
    let execution_updates = [ProjectionUpdate {
        key: EXECUTION.into(),
        expected_revision: 0,
        value: json!({}),
    }];
    let changed = PreparedCommit::new(
        "execution.admission.v1",
        0,
        "changed",
        &value,
        &[],
        &execution_updates,
        &[],
        None,
        0,
    )
    .unwrap();
    assert!(matches!(
        changed.check_batch_dependencies(&pages.iter().collect::<Vec<_>>()),
        Err(Error::InvalidInput)
    ));
}
