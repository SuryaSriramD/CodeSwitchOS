use super::*;
use serde_json::json;
const KEY: [u8; 32] = [239; 32];
fn inventory(events: usize) -> CommitInventory {
    CommitInventory {
        primary: app(),
        command: app(),
        events: vec![app(); events],
        companions: Default::default(),
    }
}
fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("cohort.db"), &KEY).unwrap();
    store
        .commit_with_inventory(
            CORE,
            0,
            "cohort-core",
            &json!({"generation":1}),
            &[],
            &[],
            &[],
            &inventory(0),
        )
        .unwrap();
    // Genuine retained provider metadata, as in the standalone provider tests;
    // no provider runtime/account or inference authority is manufactured.
    store
        .commit_with_inventory(
            "providers.connections.v1",
            0,
            "cohort-providers",
            &json!({"registry":{"revision":1,"connections":[]}}),
            &[],
            &[],
            &[],
            &inventory(0),
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let mut census = store
        .begin_native_namespace_census_with_dispatch(
            &gate,
            NativeNamespaceSelection::Admission,
            Uuid::new_v4(),
        )
        .unwrap();
    for _ in 0..1000 {
        if census.progress().unwrap().complete {
            break;
        }
        store
            .advance_native_namespace_census_with_dispatch(&gate, &mut census)
            .unwrap();
    }
    assert!(census.progress().unwrap().complete);
    store
        .initialize_empty_admission_with_dispatch(
            &gate,
            &mut census,
            &[ProjectionGuard {
                key: CORE.into(),
                expected_revision: 1,
            }],
        )
        .unwrap();
    drop(gate);
    let project = Uuid::new_v4().to_string();
    let mut owned = CommitInventory::project(&project, 1);
    owned.primary.resources.push(InventoryResource {
        kind: InventoryResourceKind::ManagedResource,
        identity: "cohort-logical-resource".into(),
        bytes: None,
    });
    store
        .commit_with_inventory(
            "cohort-event-source",
            0,
            "cohort-event-original",
            &json!({"event":1}),
            &[NewEvent::new(
                &project,
                "cohort.changed",
                json!({"event":1}),
            )],
            &[],
            &[],
            &owned,
        )
        .unwrap();
    store.namespace_current.lock().unwrap().invalidate();
    (dir, store)
}
fn finish_pair(store: &Store) -> NativeProviderAdmissionCurrent {
    let gate = store.dispatch_guard().unwrap();
    let mut owner = store
        .prepare_native_provider_admission_current_with_dispatch(&gate)
        .unwrap()
        .unwrap();
    for _ in 0..2000 {
        if owner.progress().complete {
            return owner;
        }
        store
            .advance_native_provider_admission_current_with_dispatch(&gate, &mut owner)
            .unwrap();
    }
    panic!("small pair fixture exceeded finite real census allowance");
}
fn frozen_sources(store: &Store, selections: &[NativeNamespaceSelection]) -> CohortSources {
    let mut c = store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let sources = capture_cohort_in(&tx, &KEY, selections, &mut |_| Ok(())).unwrap();
    tx.commit().unwrap();
    sources
}
fn finish_sources(store: &Store, sources: &mut CohortSources) {
    for _ in 0..2000 {
        if sources.progress().complete {
            return;
        }
        let mut c = store.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        advance_cohort_in(&tx, &KEY, sources, &mut |_| Ok(())).unwrap();
        tx.commit().unwrap();
    }
    panic!("small source fixture exceeded finite real census allowance");
}
fn pair_selections() -> [NativeNamespaceSelection; 2] {
    [
        NativeNamespaceSelection::ProviderConnections,
        NativeNamespaceSelection::Admission,
    ]
}
#[test]
fn pair_matches_independent_proofs_and_authenticates_each_physical_row_once() {
    let (_dir, store) = fixture();
    // Quotes, slash and Unicode exercise the physical tuple hash's JSON
    // escaping; source bytes remain authenticated and the old digest is oracle.
    store
        .commit_with_inventory(
            "cohort-\"escaped\\é",
            0,
            "cohort-\"command\\雪",
            &json!({"revision":1}),
            &[],
            &[],
            &[],
            &inventory(0),
        )
        .unwrap();
    let selections = pair_selections();
    let mut sources = frozen_sources(&store, &selections);
    let mut independent = {
        let mut c = store.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        selections
            .iter()
            .map(|s| {
                namespace::Scan::capture(
                    &tx,
                    &KEY,
                    &s.selected().unwrap(),
                    &s.bootstrap().unwrap(),
                    &mut |_| Ok(()),
                )
                .unwrap()
            })
            .collect::<Vec<_>>()
    };
    namespace::cohort_counts_for_test(true);
    finish_sources(&store, &mut sources);
    assert!(namespace::cohort_tables_for_test()
        .into_iter()
        .all(|count| count > 0));
    let (physical, fanout) = namespace::cohort_counts_for_test(true);
    assert_eq!(physical as u64, sources.progress().physical_rows);
    assert_eq!(fanout, physical * 2);
    for (index, scan) in independent.iter_mut().enumerate() {
        for _ in 0..2000 {
            if scan.complete().unwrap() {
                break;
            }
            let mut c = store.lock().unwrap();
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Deferred)
                .unwrap();
            scan.advance(&tx, &KEY, &mut |_| Ok(())).unwrap();
            tx.commit().unwrap();
        }
        assert!(scan.complete().unwrap());
        let member = sources.census.member(index).unwrap();
        assert_eq!(scan.cut(), sources.cut());
        assert_eq!(scan.latest(), member.latest());
        assert_eq!(scan.namespace_writes(), member.namespace_writes());
        assert_eq!(scan.originals(), member.originals());
        assert_eq!(scan.rows(), member.rows());
        assert_eq!(scan.digest(), member.digest());
    }
    assert_eq!(namespace::cohort_counts_for_test(true).0, physical * 2);
    // A fresh actual pair repeats the physical proof, not a saved row token.
    let owner = finish_pair(&store);
    assert_eq!(namespace::cohort_counts_for_test(false).0, physical);
    assert_eq!(owner.progress().physical_rows, physical as u64);
    let gate = store.dispatch_guard().unwrap();
    let read = store
        .read_native_provider_admission_current_with_dispatch(&gate, &owner)
        .unwrap();
    assert_eq!(read.provider_connections.revision, 1);
    assert_eq!(read.admission.revision, 1);
}
#[test]
fn four_members_preserve_lifecycle_absence_and_produce_real_ready_owners() {
    let (_dir, store) = fixture();
    let a = Uuid::new_v4();
    let b = Uuid::new_v4();
    let lifecycle = NativeNamespaceSelection::ProjectLifecycle { project: a };
    store
        .commit_with_inventory(
            &lifecycle.selected().unwrap(),
            0,
            "cohort-lifecycle",
            &json!({"schema_version":1,"project_id":a,"generation":1,"state":"active"}),
            &[],
            &[],
            &[],
            &CommitInventory::project(&a.to_string(), 0),
        )
        .unwrap();
    let selections = [
        NativeNamespaceSelection::DesktopProjectArchive { project: a },
        lifecycle,
        NativeNamespaceSelection::DesktopProjectArchive { project: b },
        NativeNamespaceSelection::ProjectLifecycle { project: b },
    ];
    let mut sources = frozen_sources(&store, &selections);
    finish_sources(&store, &mut sources);
    for (index, selection) in selections.iter().enumerate() {
        let mut scan = {
            let mut c = store.lock().unwrap();
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Deferred)
                .unwrap();
            namespace::Scan::capture(
                &tx,
                &KEY,
                &selection.selected().unwrap(),
                &selection.bootstrap().unwrap(),
                &mut |_| Ok(()),
            )
            .unwrap()
        };
        for _ in 0..2000 {
            if scan.complete().unwrap() {
                break;
            }
            let mut c = store.lock().unwrap();
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Deferred)
                .unwrap();
            scan.advance(&tx, &KEY, &mut |_| Ok(())).unwrap();
            tx.commit().unwrap();
        }
        assert!(scan.complete().unwrap());
        let member = sources.census.member(index).unwrap();
        assert_eq!(scan.cut(), sources.cut());
        assert_eq!(scan.latest(), member.latest());
        assert_eq!(scan.namespace_writes(), member.namespace_writes());
        assert_eq!(scan.originals(), member.originals());
        assert_eq!(scan.rows(), member.rows());
        assert_eq!(scan.digest(), member.digest());
    }
    let gate = store.dispatch_guard().unwrap();
    {
        let c = store.lock().unwrap();
        let before = stamp(&c).unwrap();
        store
            .publish_completed_cohort_current(&c, before, &sources, &mut |_| Ok(()))
            .unwrap();
    }
    for project in [a, b] {
        let owner = store
            .prepare_native_project_lifecycle_inspection_with_dispatch(&gate, project)
            .unwrap();
        assert!(owner.progress().complete);
        assert_eq!(owner.progress().physical_rows, 0);
        let read = store
            .read_native_project_lifecycle_owner_with_dispatch(&gate, &owner)
            .unwrap();
        assert_eq!(read.proven_absent(), project == b);
        assert_eq!(read.project(), project);
    }
    let cache = store.namespace_current.lock().unwrap();
    assert!(!cache
        .entries
        .contains_key(&selections[0].selected().unwrap()));
    assert!(!cache
        .lifecycle_absent
        .contains_key(&selections[2].selected().unwrap()));
}
#[test]
fn late_member_hash_budget_refuses_whole_cohort_without_publication_or_resume() {
    let (_dir, store) = fixture();
    let mut sources = frozen_sources(&store, &pair_selections());
    namespace::cohort_counts_for_test(true);
    let mut refused = false;
    for _ in 0..2000 {
        let mut c = store.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        let result = advance_cohort_in(&tx, &KEY, &mut sources, &mut |_| {
            if namespace::cohort_counts_for_test(false).1 >= 2 {
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        });
        if result.is_err() {
            assert_eq!(namespace::cohort_counts_for_test(false).1, 2);
            assert!(sources.progress().interrupted);
            assert!(!sources.progress().complete);
            assert!(advance_cohort_in(&tx, &KEY, &mut sources, &mut |_| Ok(())).is_err());
            refused = true;
            break;
        }
    }
    assert!(refused);
    let cache = store.namespace_current.lock().unwrap();
    assert!(cache.entries.is_empty());
    assert!(cache.lifecycle_absent.is_empty());
}
#[test]
fn final_cache_budget_has_no_prefix_publication_and_protects_both_members() {
    let (_dir, store) = fixture();
    let mut sources = frozen_sources(&store, &pair_selections());
    finish_sources(&store, &mut sources);
    let c = store.lock().unwrap();
    let before = stamp(&c).unwrap();
    assert!(store
        .publish_completed_cohort_current(&c, before, &sources, &mut |n| if n == 0 {
            Err(Error::InvalidInput)
        } else {
            Ok(())
        })
        .is_err());
    assert!(store.namespace_current.lock().unwrap().entries.is_empty());
    // Capacity policy unit fixture only. These deliberately unrelated cache
    // slots are never read as proof and are not used to qualify another source.
    {
        let binding = sources.candidates[0].as_ref().unwrap().clone();
        let mut cache = store.namespace_current.lock().unwrap();
        cache.stamp = Some(before);
        cache.cut = Some(sources.cut());
        for index in 0..MAX_CACHED {
            cache
                .entries
                .insert(format!("capacity-only:{index}"), binding.clone());
        }
    }
    store
        .publish_completed_cohort_current(&c, before, &sources, &mut |_| Ok(()))
        .unwrap();
    let cache = store.namespace_current.lock().unwrap();
    assert_eq!(cache.entries.len(), MAX_CACHED);
    for selection in pair_selections() {
        assert!(cache.entries.contains_key(&selection.selected().unwrap()));
    }
}
#[test]
fn wrong_store_source_writes_and_reopened_owner_never_refresh_original_custody() {
    let (_dir, store) = fixture();
    let (_other, other) = fixture();
    let gate = store.dispatch_guard().unwrap();
    let mut owner = store
        .prepare_native_provider_admission_current_with_dispatch(&gate)
        .unwrap()
        .unwrap();
    let other_gate = other.dispatch_guard().unwrap();
    assert!(other
        .advance_native_provider_admission_current_with_dispatch(&other_gate, &mut owner)
        .is_err());
    drop(other_gate);
    drop(gate);
    store
        .commit_with_inventory(
            "cohort-unrelated",
            0,
            "cohort-write",
            &json!({"revision":1}),
            &[],
            &[],
            &[],
            &inventory(0),
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .advance_native_provider_admission_current_with_dispatch(&gate, &mut owner)
        .is_err());
    assert!(owner.progress().interrupted);
    assert!(!owner.progress().complete);
    assert!(store
        .advance_native_provider_admission_current_with_dispatch(&gate, &mut owner)
        .is_err());
}
#[test]
fn missing_pair_member_is_unavailable_and_invalid_members_never_capture() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("missing.db"), &KEY).unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .prepare_native_provider_admission_current_with_dispatch(&gate)
        .unwrap()
        .is_none());
    assert!(store
        .namespace_current
        .lock()
        .unwrap()
        .lifecycle_absent
        .is_empty());
    let mut c = store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    assert!(capture_cohort_in(
        &tx,
        &KEY,
        &[
            NativeNamespaceSelection::Admission,
            NativeNamespaceSelection::Admission
        ],
        &mut |_| Ok(())
    )
    .is_err());
    assert!(
        namespace::Cohort::capture(&tx, &KEY, &[("a".into(), "b".into())], &mut |_| Ok(()))
            .is_err()
    );
    assert!(namespace::Cohort::capture(
        &tx,
        &KEY,
        &[("a".into(), "b".into()), ("b".into(), "c".into())],
        &mut |_| Ok(())
    )
    .is_err());
}
#[test]
fn fresh_corrupt_original_never_becomes_current() {
    let (_dir, store) = fixture();
    let mut sources = frozen_sources(&store, &pair_selections());
    // Actual public original corruption before a new proof; no protected
    // witness or inventory is deleted to make the fixture appear unused.
    {
        let c = store.lock().unwrap();
        assert_eq!(c.execute("UPDATE commands SET request_hash='corrupt-original' WHERE command_id='cohort-providers'",[]).unwrap(),1);
    }
    let mut rejected = false;
    for _ in 0..2000 {
        let mut c = store.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        if advance_cohort_in(&tx, &KEY, &mut sources, &mut |_| Ok(())).is_err() {
            rejected = true;
            break;
        }
    }
    assert!(rejected);
    assert!(sources.progress().interrupted);
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .prepare_native_provider_admission_current_with_dispatch(&gate)
        .is_err());
    assert!(store.namespace_current.lock().unwrap().entries.is_empty());
}
#[test]
fn cumulative_byte_and_terminal_read_budget_are_not_reset_per_member() {
    let (_dir, store) = fixture();
    let mut c = store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut costs = [0usize; 2];
    for (index, selection) in pair_selections().iter().enumerate() {
        candidate(&tx, &KEY, selection, &mut |n| {
            costs[index] = costs[index].checked_add(n).ok_or(Error::InvalidInput)?;
            Ok(())
        })
        .unwrap()
        .unwrap();
    }
    assert!(costs.iter().all(|cost| *cost > 0));
    let base = 2 * 4096;
    let limit = base + *costs.iter().max().unwrap();
    assert!(costs.iter().all(|cost| base + cost <= limit));
    assert!(base + costs.iter().sum::<usize>() > limit);
    let mut total = 0usize;
    assert!(capture_cohort_in(&tx, &KEY, &pair_selections(), &mut |n| {
        total = total.checked_add(n).ok_or(Error::InvalidInput)?;
        if total > limit {
            Err(Error::InvalidInput)
        } else {
            Ok(())
        }
    })
    .is_err());
    assert!(total > limit);
    assert!(
        total > base + costs[0],
        "the first member fully fits before aggregate refusal"
    );
    drop(tx);
    drop(c);
    let mut sources = frozen_sources(&store, &pair_selections());
    finish_sources(&store, &mut sources);
    let mut c = store.lock().unwrap();
    let tx = c
        .transaction_with_behavior(TransactionBehavior::Deferred)
        .unwrap();
    let mut calls = 0usize;
    read_cohort_in(&tx, &KEY, &sources, &mut |n| {
        if n == 0 {
            calls += 1;
        }
        Ok(())
    })
    .unwrap();
    assert!(calls > 1);
    let mut seen = 0usize;
    assert!(read_cohort_in(&tx, &KEY, &sources, &mut |n| {
        if n == 0 {
            seen += 1;
            if seen == calls {
                return Err(Error::InvalidInput);
            }
        }
        Ok(())
    })
    .is_err());
    assert_eq!(seen, calls);
}
#[test]
fn late_candidate_terminal_failure_never_publishes_earlier_member() {
    let (_dir, store) = fixture();
    let mut sources = frozen_sources(&store, &pair_selections());
    // Mutate only the private frozen expected binding in this unit fixture.
    // Actual storage remains genuine: all original/physical proof succeeds,
    // and the final second-member equality must refuse the altered expectation.
    sources.candidates[1].as_mut().unwrap().digest = "0".repeat(64);
    let mut rejected = false;
    for _ in 0..2000 {
        let mut c = store.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        if advance_cohort_in(&tx, &KEY, &mut sources, &mut |_| Ok(())).is_err() {
            rejected = true;
            break;
        }
    }
    assert!(rejected);
    assert!(sources.progress().interrupted);
    assert!(store.namespace_current.lock().unwrap().entries.is_empty());
}
#[test]
fn each_physical_surface_still_rejects_damage_after_original_passes() {
    let mutations = [
        "UPDATE commands SET request_hash='corrupt-original' WHERE command_id='cohort-providers'",
        "UPDATE data_inventory_commits SET base_request_hash=printf('%064d',0) WHERE command_id='cohort-providers'",
        "UPDATE data_inventory_records SET content_hash=printf('%064d',0) WHERE record_kind='command' AND record_id='cohort-providers'",
        "UPDATE projections SET value_json='{}' WHERE projection_key='providers.connections.v1'",
        "UPDATE events SET payload_json='{}' WHERE sequence=(SELECT MIN(sequence) FROM events)",
        "UPDATE outbox SET event_sequence=999999 WHERE rowid=(SELECT MIN(rowid) FROM outbox)",
        "UPDATE event_search SET body='{}' WHERE rowid=(SELECT MIN(rowid) FROM event_search)",
        "UPDATE data_inventory_references SET resource_id='cohort-wrong-resource' WHERE rowid=(SELECT MIN(rowid) FROM data_inventory_references)",
    ];
    for mutation in mutations {
        let (_dir, store) = fixture();
        let mut sources = frozen_sources(&store, &pair_selections());
        let expected_originals = sources.cut().terminal_sequence() * 2;
        for _ in 0..2000 {
            if sources.progress().original_records == expected_originals {
                break;
            }
            let mut c = store.lock().unwrap();
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Deferred)
                .unwrap();
            advance_cohort_in(&tx, &KEY, &mut sources, &mut |_| Ok(())).unwrap();
            tx.commit().unwrap();
        }
        assert_eq!(sources.progress().original_records, expected_originals);
        assert_eq!(sources.progress().physical_rows, 0);
        {
            // Deliberate disposable lower-proof corruption. A real Store owner
            // would already reject the changed stamp before another page.
            let c = store.lock().unwrap();
            c.pragma_update(None, "foreign_keys", false).unwrap();
            assert_eq!(c.execute(mutation, []).unwrap(), 1, "{mutation}");
            c.pragma_update(None, "foreign_keys", true).unwrap();
        }
        let mut rejected = false;
        for _ in 0..2000 {
            let mut c = store.lock().unwrap();
            let tx = c
                .transaction_with_behavior(TransactionBehavior::Deferred)
                .unwrap();
            if advance_cohort_in(&tx, &KEY, &mut sources, &mut |_| Ok(())).is_err() {
                rejected = true;
                break;
            }
            assert!(!sources.progress().complete, "damage passed: {mutation}");
        }
        assert!(rejected, "damage passed: {mutation}");
        assert!(sources.progress().interrupted);
        assert!(store.namespace_current.lock().unwrap().entries.is_empty());
    }
}
#[test]
fn original_local_budget_expiry_and_external_write_are_refusals() {
    let (dir, store) = fixture();
    let mut sources = frozen_sources(&store, &pair_selections());
    let mut budget = Budget::new();
    budget.at = Instant::now() - Duration::from_secs(6);
    {
        let mut c = store.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        assert!(advance_cohort_in(&tx, &KEY, &mut sources, &mut |n| budget.charge(n)).is_err());
    }
    assert!(sources.progress().interrupted);
    let gate = store.dispatch_guard().unwrap();
    let mut owner = store
        .prepare_native_provider_admission_current_with_dispatch(&gate)
        .unwrap()
        .unwrap();
    drop(gate);
    let external = Store::open(dir.path().join("cohort.db"), &KEY).unwrap();
    external
        .commit_with_inventory(
            "cohort-external",
            0,
            "cohort-external-original",
            &json!({"revision":1}),
            &[],
            &[],
            &[],
            &inventory(0),
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .advance_native_provider_admission_current_with_dispatch(&gate, &mut owner)
        .is_err());
    assert!(owner.progress().interrupted);
    assert!(store.namespace_current.lock().unwrap().entries.is_empty());
}
#[test]
fn same_stamp_without_completed_cut_does_not_adopt_existing_entries() {
    let (_dir, store) = fixture();
    let mut sources = frozen_sources(&store, &pair_selections());
    finish_sources(&store, &mut sources);
    let c = store.lock().unwrap();
    let before = stamp(&c).unwrap();
    {
        let mut cache = store.namespace_current.lock().unwrap();
        cache.stamp = Some(before);
        cache.cut = None;
        cache.entries.insert(
            "unqualified-capacity-fixture".into(),
            sources.candidates[0].clone().unwrap(),
        );
    }
    assert!(store
        .publish_completed_cohort_current(&c, before, &sources, &mut |_| Ok(()))
        .is_err());
    let cache = store.namespace_current.lock().unwrap();
    assert_eq!(cache.entries.len(), 1);
    assert!(cache.cut.is_none());
    assert!(!cache.entries.contains_key("providers.connections.v1"));
}
#[test]
fn escaped_physical_tuple_has_precharged_fanout_and_rejects_before_hash_publication() {
    let (_dir, store) = fixture();
    let primary = "cohort-\"escaped\\é";
    let original = "cohort-\"command\\雪";
    store
        .commit_with_inventory(
            primary,
            0,
            original,
            &json!({"revision":1}),
            &[],
            &[],
            &[],
            &inventory(0),
        )
        .unwrap();
    let expected = (64 + primary.len() + original.len()) * 6 + 256;
    let actual = serde_json::to_vec(&("0".repeat(64), 7usize, 123i64, (primary, original)))
        .unwrap()
        .len();
    assert!(expected > actual);
    let mut sources = frozen_sources(&store, &pair_selections());
    let mut denied = false;
    for _ in 0..2000 {
        let mut c = store.lock().unwrap();
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Deferred)
            .unwrap();
        let result = advance_cohort_in(&tx, &KEY, &mut sources, &mut |n| {
            if n == expected {
                denied = true;
                Err(Error::InvalidInput)
            } else {
                Ok(())
            }
        });
        if result.is_err() {
            assert!(denied);
            break;
        }
    }
    assert!(denied);
    assert!(sources.progress().interrupted);
    assert!(!sources.progress().complete);
    assert!(store.namespace_current.lock().unwrap().entries.is_empty());
}
#[test]
fn missing_previously_cached_head_refuses_instead_of_plain_unavailable() {
    let (_dir, store) = fixture();
    let _owner = finish_pair(&store);
    {
        let c = store.lock().unwrap();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        assert_eq!(
            c.execute(
                "DELETE FROM projections WHERE projection_key='providers.connections.v1'",
                []
            )
            .unwrap(),
            1
        );
        c.pragma_update(None, "foreign_keys", true).unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    assert!(matches!(
        store.prepare_native_provider_admission_current_with_dispatch(&gate),
        Err(Error::IntegrityFailed)
    ));
    assert!(store.namespace_current.lock().unwrap().entries.is_empty());
}
