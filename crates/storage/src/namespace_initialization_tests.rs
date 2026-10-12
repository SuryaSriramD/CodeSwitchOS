use super::*;
use serde_json::json;
const KEY: [u8; 32] = [201; 32];
fn fixture() -> (tempfile::TempDir, Store) {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("state.db"), &KEY).unwrap();
    let a = app();
    store
        .commit_with_inventory(
            CORE,
            0,
            "native-namespace-core",
            &json!({"generation":1}),
            &[],
            &[],
            &[],
            &CommitInventory {
                primary: a.clone(),
                command: a,
                events: vec![],
                companions: Default::default(),
            },
        )
        .unwrap();
    (dir, store)
}
fn guards() -> Vec<ProjectionGuard> {
    vec![ProjectionGuard {
        key: CORE.into(),
        expected_revision: 1,
    }]
}
fn census(
    store: &Store,
    selection: NativeNamespaceSelection,
    original: Uuid,
) -> NativeNamespaceCensus {
    let gate = store.dispatch_guard().unwrap();
    let mut run = store
        .begin_native_namespace_census_with_dispatch(&gate, selection, original)
        .unwrap();
    for _ in 0..500 {
        if run.progress().unwrap().complete {
            return run;
        }
        store
            .advance_native_namespace_census_with_dispatch(&gate, &mut run)
            .unwrap();
    }
    panic!("bounded namespace fixture did not complete")
}
fn counts(store: &Store) -> (u64, u64, u64) {
    store.lock().unwrap().query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM projections),(SELECT count(*) FROM events)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
}
fn grant(selection: &NativeNamespaceSelection, original: Uuid) -> Value {
    let (project, connection) = match selection {
        NativeNamespaceSelection::ExternalReadGrant {
            project,
            connection,
        }
        | NativeNamespaceSelection::GitHubPublicationGrant {
            project,
            connection,
        } => (project, connection),
        _ => panic!(),
    };
    let mut value = json!({"format":1,"revision":1,"generation":1,"original":original,"project":project,"connection":connection,"previousDigest":null,"guards":guards(),"rights":["draftPullRequest"]});
    if matches!(
        selection,
        NativeNamespaceSelection::GitHubPublicationGrant { .. }
    ) {
        value["revoked"] = json!(false);
        value["rights"] = json!(["draftPullRequest", "newBranch"]);
    } else {
        value["rights"] = json!(["files", "issues", "pullRequests"]);
    }
    value
}
#[test]
fn actual_full_census_initializes_only_empty_admission_and_cold_original_readback() {
    let (dir, store) = fixture();
    let original = Uuid::new_v4();
    let mut run = census(&store, NativeNamespaceSelection::Admission, original);
    let progress = run.progress().unwrap();
    assert!(progress.original_records > 0 && progress.physical_rows > 0);
    assert_eq!(progress.namespace_writes, 0);
    let gate = store.dispatch_guard().unwrap();
    let receipt = store
        .initialize_empty_admission_with_dispatch(&gate, &mut run, &guards())
        .unwrap();
    assert_eq!(receipt.original, original);
    assert_eq!(receipt.projection.revision, 1);
    for field in [
        "policies",
        "profiles",
        "accountLimits",
        "attempts",
        "acknowledgments",
    ] {
        assert_eq!(receipt.projection.value[field], json!({}));
    }
    assert!(receipt.projection.value.get("reviewerCapacity").is_none());
    assert!(!receipt.result.duplicate);
    let after = counts(&store);
    assert!(store
        .initialize_empty_admission_with_dispatch(&gate, &mut run, &guards())
        .is_err());
    assert_eq!(counts(&store), after);
    drop(gate);
    let reopened = Store::open(dir.path().join("state.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    let historical = reopened
        .read_native_namespace_initialization_with_dispatch(
            &gate,
            NativeNamespaceSelection::Admission,
            original,
        )
        .unwrap()
        .unwrap();
    assert_eq!(historical.projection.value, receipt.projection.value);
    assert_eq!(historical.result, receipt.result);
    assert_eq!(counts(&reopened), after);
    assert!(reopened
        .advance_native_namespace_census_with_dispatch(&gate, &mut run)
        .is_err());
}
#[test]
fn both_exact_grant_domains_consume_proof_in_first_fixed_original_and_keep_body_bytes() {
    for publication in [false, true] {
        let (_dir, store) = fixture();
        let project = Uuid::new_v4();
        let connection = Uuid::new_v4();
        let original = Uuid::new_v4();
        let selection = if publication {
            NativeNamespaceSelection::GitHubPublicationGrant {
                project,
                connection,
            }
        } else {
            NativeNamespaceSelection::ExternalReadGrant {
                project,
                connection,
            }
        };
        let mut run = census(&store, selection.clone(), original);
        let value = grant(&selection, original);
        let gate = store.dispatch_guard().unwrap();
        let receipt = if publication {
            store.initialize_github_publication_grant_with_dispatch(
                &gate,
                &mut run,
                &value,
                &guards(),
            )
        } else {
            store.initialize_external_read_grant_with_dispatch(&gate, &mut run, &value, &guards())
        }
        .unwrap();
        assert_eq!(receipt.projection.value, value);
        let historical = store
            .read_native_namespace_initialization_with_dispatch(&gate, selection.clone(), original)
            .unwrap()
            .unwrap();
        assert_eq!(historical.result, receipt.result);
        assert_eq!(historical.projection.value, value);
        assert_eq!(
            store
                .projection_revision_with_ownership(&selection.bootstrap().unwrap())
                .unwrap(),
            Some((1, app().ownership))
        );
        drop(gate);
        let occupied = census(&store, selection, Uuid::new_v4());
        assert_eq!(occupied.progress().unwrap().namespace_writes, 2);
    }
}
#[test]
fn incomplete_cross_store_wrong_domain_and_any_intervening_writer_cannot_initialize() {
    for damage in 0..4 {
        let (dir, store) = fixture();
        let gate = store.dispatch_guard().unwrap();
        let mut run = store
            .begin_native_namespace_census_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission,
                Uuid::new_v4(),
            )
            .unwrap();
        if damage != 0 {
            while !run.progress().unwrap().complete {
                store
                    .advance_native_namespace_census_with_dispatch(&gate, &mut run)
                    .unwrap();
            }
        }
        if damage == 1 {
            store
                .commit_with_inventory(
                    "other.original",
                    0,
                    "after-namespace-cut",
                    &json!({"v":1}),
                    &[],
                    &[],
                    &[],
                    &CommitInventory {
                        primary: app(),
                        command: app(),
                        events: vec![],
                        companions: Default::default(),
                    },
                )
                .unwrap();
        }
        let before = counts(&store);
        match damage {
            2 => {
                let reopened = Store::open(dir.path().join("state.db"), &KEY).unwrap();
                let current = reopened.dispatch_guard().unwrap();
                assert!(reopened
                    .initialize_empty_admission_with_dispatch(&current, &mut run, &guards())
                    .is_err());
            }
            3 => assert!(store
                .initialize_external_read_grant_with_dispatch(
                    &gate,
                    &mut run,
                    &json!({}),
                    &guards()
                )
                .is_err()),
            _ => assert!(store
                .initialize_empty_admission_with_dispatch(&gate, &mut run, &guards())
                .is_err()),
        }
        assert_eq!(counts(&store), before);
        assert!(store
            .load_projection("execution.admission.v1")
            .unwrap()
            .is_none());
    }
}
fn forget_public(store: &Store, name: &str, command: &str) {
    let c = store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE origin_command_id=?1",
        [command],
    )
    .unwrap();
    c.execute(
        "DELETE FROM data_inventory_commits WHERE command_id=?1",
        [command],
    )
    .unwrap();
    c.execute("DELETE FROM commands WHERE command_id=?1", [command])
        .unwrap();
    c.execute("DELETE FROM projections WHERE projection_key=?1", [name])
        .unwrap();
}
#[test]
fn deleted_all_public_prior_primary_or_companion_keeps_namespace_unavailable() {
    for companion in [false, true] {
        let (_dir, store) = fixture();
        let name = "execution.admission.v1";
        let command = "previous-namespace-original";
        if companion {
            let updates = [ProjectionUpdate {
                key: name.into(),
                expected_revision: 0,
                value: json!({"revision":1}),
            }];
            store
                .commit_with_inventory(
                    "other.primary",
                    0,
                    command,
                    &json!({"v":1}),
                    &[],
                    &updates,
                    &[],
                    &CommitInventory {
                        primary: app(),
                        command: app(),
                        events: vec![],
                        companions: [(name.into(), app())].into(),
                    },
                )
                .unwrap();
            forget_public(&store, "other.primary", command);
            store
                .lock()
                .unwrap()
                .execute("DELETE FROM projections WHERE projection_key=?1", [name])
                .unwrap();
        } else {
            store
                .commit_with_inventory(
                    name,
                    0,
                    command,
                    &json!({"revision":1}),
                    &[],
                    &[],
                    &[],
                    &CommitInventory {
                        primary: app(),
                        command: app(),
                        events: vec![],
                        companions: Default::default(),
                    },
                )
                .unwrap();
            forget_public(&store, name, command);
        }
        let before = counts(&store);
        let gate = store.dispatch_guard().unwrap();
        match store.begin_native_namespace_census_with_dispatch(
            &gate,
            NativeNamespaceSelection::Admission,
            Uuid::new_v4(),
        ) {
            Err(Error::IntegrityFailed) => {}
            Err(error) => panic!("unexpected missing-original refusal: {error:?}"),
            Ok(mut run) => {
                let mut refused = false;
                for _ in 0..500 {
                    match store.advance_native_namespace_census_with_dispatch(&gate, &mut run) {
                        Err(Error::IntegrityFailed) => {
                            refused = true;
                            break;
                        }
                        Err(error) => panic!("unexpected missing-original refusal: {error:?}"),
                        Ok(progress) => assert!(
                            !progress.complete,
                            "protected missing original became absence"
                        ),
                    }
                }
                assert!(refused);
                assert!(run.progress().unwrap().interrupted);
                assert!(store
                    .initialize_empty_admission_with_dispatch(&gate, &mut run, &guards())
                    .is_err());
            }
        }
        assert_eq!(counts(&store), before);
    }
}
#[test]
fn unprotected_survivor_or_private_witness_damage_cannot_complete() {
    for damage in 0..2 {
        let (_dir, store) = fixture();
        let c = store.lock().unwrap();
        if damage == 0 {
            c.execute("INSERT INTO projections(projection_key,revision,value_json) VALUES('foreign-survivor',1,'{}')",[]).unwrap();
        } else {
            let private = format!(
                "execution-continuity:footprint:v1:{}",
                hash(b"native-namespace-core")
            );
            c.pragma_update(None, "foreign_keys", "OFF").unwrap();
            c.execute("DELETE FROM commands WHERE command_id=?1", [private])
                .unwrap();
        }
        drop(c);
        let before = counts(&store);
        let gate = store.dispatch_guard().unwrap();
        let started = store.begin_native_namespace_census_with_dispatch(
            &gate,
            NativeNamespaceSelection::Admission,
            Uuid::new_v4(),
        );
        let mut refused = started.is_err();
        if let Ok(mut run) = started {
            for _ in 0..500 {
                match store.advance_native_namespace_census_with_dispatch(&gate, &mut run) {
                    Err(_) => {
                        refused = true;
                        break;
                    }
                    Ok(progress) => assert!(!progress.complete),
                }
            }
        }
        assert!(refused);
        assert_eq!(counts(&store), before);
    }
}
#[test]
fn generic_reserved_companion_writes_are_refused_and_original_loss_never_reinitializes() {
    let (_dir, store) = fixture();
    let selected = NativeNamespaceSelection::Admission;
    let control = selected.bootstrap().unwrap();
    let before = counts(&store);
    assert!(store
        .commit(
            &control,
            0,
            "forged-namespace-bootstrap",
            &json!({"format":1}),
            &[]
        )
        .is_err());
    assert!(store
        .commit_with_updates(
            "other.primary",
            0,
            "forged-namespace-companion",
            &json!({}),
            &[],
            &[ProjectionUpdate {
                key: control.clone(),
                expected_revision: 0,
                value: json!({})
            }],
            &[]
        )
        .is_err());
    assert_eq!(counts(&store), before);
    let original = Uuid::new_v4();
    let mut run = census(&store, selected.clone(), original);
    let gate = store.dispatch_guard().unwrap();
    store
        .initialize_empty_admission_with_dispatch(&gate, &mut run, &guards())
        .unwrap();
    store
        .lock()
        .unwrap()
        .execute("DELETE FROM projections WHERE projection_key=?1", [control])
        .unwrap();
    let before = counts(&store);
    assert!(store
        .read_native_namespace_initialization_with_dispatch(&gate, selected, original)
        .is_err());
    assert!(store
        .initialize_empty_admission_with_dispatch(&gate, &mut run, &guards())
        .is_err());
    assert_eq!(counts(&store), before);
}
#[test]
fn interrupted_atomic_publication_and_lost_commit_reply_keep_one_original() {
    for committed in [false, true] {
        let (dir, store) = fixture();
        let original = Uuid::new_v4();
        let mut run = census(&store, NativeNamespaceSelection::Admission, original);
        let before = counts(&store);
        let gate = store.dispatch_guard().unwrap();
        let value = json!({"revision":1,"lastCommandDigest":"a".repeat(64),"policies":{},"accountLimits":{},"profiles":{},"acknowledgments":{},"attempts":{}});
        let mut staged = 0;
        assert!(store
            .initialize_native_namespace(&gate, &mut run, &value, &guards(), &mut |boundary| {
                if boundary == observation::CommitBoundary::ProjectionStaged {
                    staged += 1;
                }
                if (!committed && staged == 2)
                    || (committed && boundary == observation::CommitBoundary::Committed)
                {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            })
            .is_err());
        let after = counts(&store);
        if committed {
            assert!(after.0 > before.0);
        } else {
            assert_eq!(after, before);
        }
        assert!(store
            .initialize_empty_admission_with_dispatch(&gate, &mut run, &guards())
            .is_err());
        drop(gate);
        let reopened = Store::open(dir.path().join("state.db"), &KEY).unwrap();
        let gate = reopened.dispatch_guard().unwrap();
        let original = reopened
            .read_native_namespace_initialization_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission,
                original,
            )
            .unwrap();
        assert_eq!(original.is_some(), committed);
        assert_eq!(counts(&reopened), after);
    }
}

#[test]
fn later_primary_revisions_keep_exact_initialization_original_readable() {
    let (_dir, store) = fixture();
    let original = Uuid::new_v4();
    let mut run = census(&store, NativeNamespaceSelection::Admission, original);
    let gate = store.dispatch_guard().unwrap();
    let initial = store
        .initialize_empty_admission_with_dispatch(&gate, &mut run, &guards())
        .unwrap();
    let mut changed = initial.projection.value.clone();
    changed["revision"] = json!(2);
    changed["lastCommandDigest"] = json!("b".repeat(64));
    store
        .commit_with_inventory(
            "execution.admission.v1",
            1,
            "later-admission-original",
            &changed,
            &[],
            &[],
            &guards(),
            &CommitInventory {
                primary: app(),
                command: app(),
                events: vec![],
                companions: Default::default(),
            },
        )
        .unwrap();
    let before = counts(&store);
    let recovered = store
        .read_native_namespace_initialization_with_dispatch(
            &gate,
            NativeNamespaceSelection::Admission,
            original,
        )
        .unwrap()
        .unwrap();
    assert_eq!(recovered.projection.value, initial.projection.value);
    assert_eq!(recovered.result, initial.result);
    assert_eq!(
        store
            .load_projection("execution.admission.v1")
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert_eq!(counts(&store), before);
}

#[test]
fn grant_first_write_rejects_foreign_unsorted_duplicate_rights_and_changed_original() {
    for publication in [false, true] {
        for damage in 0..6 {
            let (_dir, store) = fixture();
            let selection = if publication {
                NativeNamespaceSelection::GitHubPublicationGrant {
                    project: Uuid::new_v4(),
                    connection: Uuid::new_v4(),
                }
            } else {
                NativeNamespaceSelection::ExternalReadGrant {
                    project: Uuid::new_v4(),
                    connection: Uuid::new_v4(),
                }
            };
            let original = Uuid::new_v4();
            let mut run = census(&store, selection.clone(), original);
            let mut value = grant(&selection, original);
            match damage {
                0 => value["rights"] = json!(["arbitraryShell"]),
                1 => value["rights"].as_array_mut().unwrap().reverse(),
                2 => {
                    let first = value["rights"][0].clone();
                    value["rights"] = json!([first, first]);
                }
                3 => value["original"] = json!(Uuid::new_v4()),
                4 => value["project"] = json!(Uuid::new_v4()),
                5 => value["guards"] = json!([]),
                _ => unreachable!(),
            }
            let before = counts(&store);
            let gate = store.dispatch_guard().unwrap();
            let result = if publication {
                store.initialize_github_publication_grant_with_dispatch(
                    &gate,
                    &mut run,
                    &value,
                    &guards(),
                )
            } else {
                store.initialize_external_read_grant_with_dispatch(
                    &gate,
                    &mut run,
                    &value,
                    &guards(),
                )
            };
            assert!(result.is_err());
            assert_eq!(counts(&store), before);
            assert!(store
                .load_projection(&selection.selected().unwrap())
                .unwrap()
                .is_none());
        }
    }
}
