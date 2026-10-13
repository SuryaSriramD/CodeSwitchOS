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
                .commit_with_inventory_with_dispatch(
                    &gate,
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
                drop(gate);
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
        .commit_with_inventory_with_dispatch(
            &gate,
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

fn initial(store: &Store) -> NativeNamespaceReceipt {
    let mut run = census(store, NativeNamespaceSelection::Admission, Uuid::new_v4());
    let gate = store.dispatch_guard().unwrap();
    store
        .initialize_empty_admission_with_dispatch(&gate, &mut run, &guards())
        .unwrap()
}
fn current(store: &Store) -> Result<Option<Projection>> {
    store.read_native_namespace_current(NativeNamespaceSelection::Admission)
}
fn warm(store: &Store) {
    let gate = store.dispatch_guard().unwrap();
    let mut run = store
        .prepare_native_namespace_current_with_dispatch(&gate, NativeNamespaceSelection::Admission)
        .unwrap()
        .unwrap();
    for _ in 0..1000 {
        if run.progress().complete {
            return;
        }
        store
            .advance_native_namespace_current_with_dispatch(&gate, &mut run)
            .unwrap();
    }
    panic!("bounded fixture did not finish protected current proof")
}
fn unrelated(store: &Store, command: &str) {
    store
        .commit_with_inventory(
            &format!("namespace-test.{command}"),
            0,
            command,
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
#[test]
fn current_cache_seeds_and_tracks_only_actual_native_primary_and_companion_successors() {
    let (_dir, store) = fixture();
    let first = initial(&store);
    assert_eq!(current(&store).unwrap().unwrap(), first.projection);
    unrelated(&store, "native-unrelated");
    assert_eq!(current(&store).unwrap().unwrap(), first.projection);
    let gate = store.dispatch_guard().unwrap();
    assert!(
        store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission
            )
            .unwrap()
            .unwrap()
            .progress()
            .complete
    );
    let mut second = first.projection.value.clone();
    second["revision"] = json!(2);
    let inventory = CommitInventory {
        primary: app(),
        command: app(),
        events: vec![],
        companions: Default::default(),
    };
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            "execution.admission.v1",
            1,
            "current-primary-two",
            &second,
            &[],
            &[],
            &guards(),
            &inventory,
        )
        .unwrap();
    assert_eq!(
        current(&store).unwrap().unwrap(),
        Projection {
            revision: 2,
            value: second.clone()
        }
    );
    let before = counts(&store);
    assert!(
        store
            .commit_with_inventory_with_dispatch(
                &gate,
                "execution.admission.v1",
                1,
                "current-primary-two",
                &second,
                &[],
                &[],
                &guards(),
                &inventory
            )
            .unwrap()
            .duplicate
    );
    assert_eq!(counts(&store), before);
    assert!(
        store
            .prepare_native_namespace_current_with_dispatch(
                &gate,
                NativeNamespaceSelection::Admission
            )
            .unwrap()
            .unwrap()
            .progress()
            .complete
    );
    let mut third = second;
    third["revision"] = json!(3);
    store
        .commit_with_inventory_with_dispatch(
            &gate,
            "other-primary",
            0,
            "current-companion-three",
            &json!({"v":1}),
            &[],
            &[ProjectionUpdate {
                key: "execution.admission.v1".into(),
                expected_revision: 2,
                value: third.clone(),
            }],
            &guards(),
            &CommitInventory {
                primary: app(),
                command: app(),
                events: vec![],
                companions: [("execution.admission.v1".into(), app())].into(),
            },
        )
        .unwrap();
    assert_eq!(
        current(&store).unwrap().unwrap(),
        Projection {
            revision: 3,
            value: third
        }
    );
}
#[test]
fn current_proof_is_not_restored_and_cold_pages_write_nothing() {
    let (dir, store) = fixture();
    let first = initial(&store);
    let reopened = Store::open(dir.path().join("state.db"), &KEY).unwrap();
    assert!(matches!(
        current(&reopened),
        Err(Error::RequestClaimArchiveUnavailable)
    ));
    let before = counts(&reopened);
    warm(&reopened);
    assert_eq!(current(&reopened).unwrap().unwrap(), first.projection);
    assert_eq!(counts(&reopened), before);
    let gate = store.dispatch_guard().unwrap();
    let original = store
        .prepare_native_namespace_current_with_dispatch(&gate, NativeNamespaceSelection::Admission)
        .unwrap()
        .unwrap();
    assert!(original.progress().complete);
    drop(gate);
    let gate = reopened.dispatch_guard().unwrap();
    let mut foreign = original;
    assert!(reopened
        .advance_native_namespace_current_with_dispatch(&gate, &mut foreign)
        .is_err());
}
#[test]
fn unknown_same_connection_and_external_changes_require_complete_revalidation() {
    for outside in [false, true] {
        let (dir, store) = fixture();
        let first = initial(&store);
        if outside {
            let other = Store::open(dir.path().join("state.db"), &KEY).unwrap();
            unrelated(&other, "outside-connection-original");
        } else {
            store.lock().unwrap().execute("UPDATE projections SET value_json=value_json WHERE projection_key='execution.authority.v1'",[]).unwrap();
        }
        assert!(matches!(
            current(&store),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
        // A later recognized commit cannot heal an unrecognized gap.
        unrelated(&store, "after-unknown-change");
        assert!(matches!(
            current(&store),
            Err(Error::RequestClaimArchiveUnavailable)
        ));
        warm(&store);
        assert_eq!(current(&store).unwrap().unwrap(), first.projection);
    }
}
#[test]
fn cold_current_owner_is_interrupted_by_change_and_cannot_be_restarted() {
    let (dir, store) = fixture();
    initial(&store);
    let reopened = Store::open(dir.path().join("state.db"), &KEY).unwrap();
    let gate = reopened.dispatch_guard().unwrap();
    let mut run = reopened
        .prepare_native_namespace_current_with_dispatch(&gate, NativeNamespaceSelection::Admission)
        .unwrap()
        .unwrap();
    reopened
        .advance_native_namespace_current_with_dispatch(&gate, &mut run)
        .unwrap();
    drop(gate);
    unrelated(&reopened, "interrupt-cold-proof");
    let gate = reopened.dispatch_guard().unwrap();
    let before = counts(&reopened);
    assert!(matches!(
        reopened.advance_native_namespace_current_with_dispatch(&gate, &mut run),
        Err(Error::IntegrityFailed)
    ));
    assert!(run.progress().interrupted);
    assert!(reopened
        .advance_native_namespace_current_with_dispatch(&gate, &mut run)
        .is_err());
    assert!(current(&reopened).is_err());
    assert_eq!(counts(&reopened), before);
}
fn saved_head(store: &Store, name: &str) -> (u64, String, String, String, String) {
    store.lock().unwrap().query_row("SELECT p.revision,p.value_json,i.origin_command_id,i.content_hash,i.ownership_json FROM projections p JOIN data_inventory_records i ON i.record_kind='projection' AND i.record_id=p.projection_key WHERE p.projection_key=?1",[name],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?,r.get(3)?,r.get(4)?))).unwrap()
}
fn restore_head(store: &Store, name: &str, saved: &(u64, String, String, String, String)) {
    let c = store.lock().unwrap();
    c.execute(
        "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
        params![saved.0, saved.1, name],
    )
    .unwrap();
    c.execute("UPDATE data_inventory_records SET origin_command_id=?1,content_hash=?2,ownership_json=?3 WHERE record_kind='projection' AND record_id=?4",params![saved.2,saved.3,saved.4,name]).unwrap();
}
fn remove_public_original(store: &Store, command: &str) {
    let c = store.lock().unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c.execute(
        "DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",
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
}
fn refuse_current_recollection(store: &Store) {
    assert!(current(store).is_err());
    let before = counts(store);
    let gate = store.dispatch_guard().unwrap();
    match store
        .prepare_native_namespace_current_with_dispatch(&gate, NativeNamespaceSelection::Admission)
    {
        Err(Error::IntegrityFailed) => {}
        Err(error) => panic!("unexpected proof refusal: {error:?}"),
        Ok(None) => panic!("positive original disappeared from fixture"),
        Ok(Some(mut run)) => {
            let mut refused = false;
            for _ in 0..1000 {
                assert!(!run.progress().complete);
                match store.advance_native_namespace_current_with_dispatch(&gate, &mut run) {
                    Err(Error::IntegrityFailed) => {
                        refused = true;
                        break;
                    }
                    Err(error) => panic!("unexpected proof refusal: {error:?}"),
                    Ok(_) => {}
                }
            }
            assert!(refused);
            assert!(run.progress().interrupted);
            assert!(store
                .advance_native_namespace_current_with_dispatch(&gate, &mut run)
                .is_err());
        }
    }
    assert_eq!(counts(store), before);
}
#[test]
fn older_valid_positive_head_cannot_hide_deleted_newer_primary_or_companion_original() {
    for companion in [false, true] {
        let (_dir, store) = fixture();
        let first = initial(&store);
        let saved = saved_head(&store, "execution.admission.v1");
        let mut changed = first.projection.value;
        changed["revision"] = json!(2);
        if companion {
            store
                .commit_with_inventory(
                    "newer-primary",
                    0,
                    "newer-revocation",
                    &json!({"v":1}),
                    &[],
                    &[ProjectionUpdate {
                        key: "execution.admission.v1".into(),
                        expected_revision: 1,
                        value: changed,
                    }],
                    &guards(),
                    &CommitInventory {
                        primary: app(),
                        command: app(),
                        events: vec![],
                        companions: [("execution.admission.v1".into(), app())].into(),
                    },
                )
                .unwrap();
        } else {
            store
                .commit_with_inventory(
                    "execution.admission.v1",
                    1,
                    "newer-revocation",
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
        }
        unrelated(&store, "healthy-later-original");
        remove_public_original(&store, "newer-revocation");
        restore_head(&store, "execution.admission.v1", &saved);
        refuse_current_recollection(&store);
    }
}
#[test]
fn truncated_q_tail_cannot_hide_retained_private_survivor_even_after_row_relocation() {
    for relocate in [false, true] {
        let (_dir, store) = fixture();
        let first = initial(&store);
        let saved = saved_head(&store, "execution.admission.v1");
        let old_q = saved_head(&store, "execution.continuity.head.v1");
        let mut changed = first.projection.value;
        changed["revision"] = json!(2);
        let command = "truncated-protected-tail";
        store
            .commit_with_inventory(
                "execution.admission.v1",
                1,
                command,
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
        remove_public_original(&store, command);
        remove_public_original(
            &store,
            &format!(
                "execution-continuity:receipt:v1:{}",
                hash(command.as_bytes())
            ),
        );
        restore_head(&store, "execution.admission.v1", &saved);
        restore_head(&store, "execution.continuity.head.v1", &old_q);
        if relocate {
            store
                .lock()
                .unwrap()
                .execute(
                    "UPDATE commands SET rowid=-77 WHERE command_id=?1",
                    [format!(
                        "execution-continuity:footprint:v1:{}",
                        hash(command.as_bytes())
                    )],
                )
                .unwrap();
        }
        refuse_current_recollection(&store);
    }
}

#[test]
fn first_grant_seed_preserves_other_proofs_only_on_the_same_complete_source_cut() {
    let (_dir, store) = fixture();
    let first = initial(&store);
    for publication in [false, true] {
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
        let value = grant(&selection, original);
        let gate = store.dispatch_guard().unwrap();
        if publication {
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
        assert_eq!(
            store
                .read_native_namespace_current_with_dispatch(&gate, selection)
                .unwrap()
                .unwrap()
                .value,
            value
        );
        assert_eq!(current(&store).unwrap().unwrap(), first.projection);
    }
}
#[test]
fn current_cache_follows_committed_lost_ack_and_requires_reproof_after_rollback() {
    for committed in [false, true] {
        let (_dir, store) = fixture();
        let first = initial(&store);
        let mut changed = first.projection.value.clone();
        changed["revision"] = json!(2);
        let gate = store.dispatch_guard().unwrap();
        let before = counts(&store);
        let result = store.commit_observed_with_inventory(
            &gate,
            "execution.admission.v1",
            1,
            "observed-admission-two",
            &changed,
            &[],
            &[],
            &guards(),
            Some(&CommitInventory {
                primary: app(),
                command: app(),
                events: vec![],
                companions: Default::default(),
            }),
            |boundary| {
                if boundary
                    == if committed {
                        observation::CommitBoundary::Committed
                    } else {
                        observation::CommitBoundary::BeforeCommit
                    }
                {
                    Err(Error::InvalidInput)
                } else {
                    Ok(())
                }
            },
        );
        assert!(result.is_err());
        if committed {
            assert!(counts(&store).0 > before.0);
            assert_eq!(
                current(&store).unwrap().unwrap(),
                Projection {
                    revision: 2,
                    value: changed
                }
            );
            assert!(
                store
                    .prepare_native_namespace_current_with_dispatch(
                        &gate,
                        NativeNamespaceSelection::Admission
                    )
                    .unwrap()
                    .unwrap()
                    .progress()
                    .complete
            );
        } else {
            assert_eq!(counts(&store), before);
            assert!(matches!(
                current(&store),
                Err(Error::RequestClaimArchiveUnavailable)
            ));
            drop(gate);
            warm(&store);
            assert_eq!(current(&store).unwrap().unwrap(), first.projection);
        }
    }
}

#[test]
fn memory_control_census_counts_only_its_exact_head_and_version_namespace() {
    let (_dir, store) = fixture();
    let project = Uuid::new_v4();
    let proposal = Uuid::new_v4();
    let selection = NativeNamespaceSelection::LearningMemoryControl { project, proposal };
    let before = counts(&store);
    assert_eq!(
        census(&store, selection.clone(), Uuid::new_v4())
            .progress()
            .unwrap()
            .namespace_writes,
        0
    );
    assert_eq!(counts(&store), before);
    for (suffix, count) in [("1", 1), ("malformed", 2)] {
        // Even a malformed prior version may never imply an unused namespace.
        // This is a receipt/census fixture, not a fixed control initializer.
        let version =
            format!("project.learning.memory-control-version.v1.{project}.{proposal}.{suffix}");
        let attribution = InventoryAttribution::project(project.to_string());
        store
            .commit_with_inventory(
                &version,
                0,
                &format!("memory-version-fixture:{suffix}"),
                &json!({"revision":1}),
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: attribution.clone(),
                    command: attribution,
                    events: vec![],
                    companions: Default::default(),
                },
            )
            .unwrap();
        assert_eq!(
            census(&store, selection.clone(), Uuid::new_v4())
                .progress()
                .unwrap()
                .namespace_writes,
            count
        );
        assert_eq!(
            census(
                &store,
                NativeNamespaceSelection::LearningMemoryControl {
                    project,
                    proposal: Uuid::new_v4()
                },
                Uuid::new_v4()
            )
            .progress()
            .unwrap()
            .namespace_writes,
            0
        );
    }
    let mut occupied = census(&store, selection.clone(), Uuid::new_v4());
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .initialize_empty_admission_with_dispatch(&gate, &mut occupied, &guards())
        .is_err());
    assert!(store
        .read_native_namespace_initialization_with_dispatch(&gate, selection, Uuid::new_v4())
        .is_err());
}

#[test]
fn memory_control_current_is_exact_and_advances_only_actual_native_head_writes() {
    let (_dir, store) = fixture();
    let project = Uuid::new_v4();
    let proposal = Uuid::new_v4();
    let selection = NativeNamespaceSelection::LearningMemoryControl { project, proposal };
    let name = selection.selected().unwrap();
    let publish = |revision: u64| {
        let version =
            format!("project.learning.memory-control-version.v1.{project}.{proposal}.{revision}");
        let attribution = InventoryAttribution::project(project.to_string());
        let value = json!({"revision":revision,"disabled":revision == 2});
        store
            .commit_with_inventory(
                &name,
                revision - 1,
                &format!("memory-current-fixture:{revision}"),
                &value,
                &[],
                &[ProjectionUpdate {
                    key: version.clone(),
                    expected_revision: 0,
                    value: value.clone(),
                }],
                &[],
                &CommitInventory {
                    primary: attribution.clone(),
                    command: attribution.clone(),
                    events: vec![],
                    companions: [(version, attribution)].into(),
                },
            )
            .unwrap();
    };
    publish(1);
    assert!(store
        .read_native_namespace_current(selection.clone())
        .is_err());
    let gate = store.dispatch_guard().unwrap();
    let mut inspection = store
        .prepare_native_namespace_current_with_dispatch(&gate, selection.clone())
        .unwrap()
        .unwrap();
    let before = counts(&store);
    for _ in 0..1000 {
        if inspection.progress().complete {
            break;
        }
        store
            .advance_native_namespace_current_with_dispatch(&gate, &mut inspection)
            .unwrap();
    }
    assert!(inspection.progress().complete);
    assert_eq!(counts(&store), before);
    assert_eq!(
        store
            .read_native_namespace_current(selection.clone())
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    drop(gate);
    publish(2);
    assert_eq!(
        store
            .read_native_namespace_current(selection.clone())
            .unwrap()
            .unwrap()
            .value,
        json!({"revision":2,"disabled":true})
    );
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE projections SET value_json=value_json WHERE projection_key=?1",
            [&name],
        )
        .unwrap();
    assert!(store.read_native_namespace_current(selection).is_err());
}

#[test]
fn learning_current_only_selectors_cannot_initialize_and_proposal_requires_its_original_version() {
    let (_dir, store) = fixture();
    let project = Uuid::new_v4();
    let proposal = Uuid::new_v4();
    let selections = [
        NativeNamespaceSelection::LearningEvaluation { project },
        NativeNamespaceSelection::LearningProposal { project, proposal },
    ];
    let gate = store.dispatch_guard().unwrap();
    let before = counts(&store);
    for selection in &selections {
        assert!(store
            .begin_native_namespace_census_with_dispatch(&gate, selection.clone(), Uuid::new_v4())
            .is_err());
        assert!(store
            .read_native_namespace_initialization_with_dispatch(
                &gate,
                selection.clone(),
                Uuid::new_v4()
            )
            .is_err());
        assert!(store
            .prepare_native_namespace_current_with_dispatch(&gate, selection.clone())
            .unwrap()
            .is_none());
    }
    assert_eq!(counts(&store), before);
    drop(gate);
    let selected = &selections[1];
    let head = selected.selected().unwrap();
    let version = format!("learning-version:{project}:{proposal}:1");
    // Receipt-only fixture: the domain consumer separately authenticates the
    // complete native stage/candidate. This exercises exact version custody.
    let value = json!({"request":{"reference":{"version":1}}});
    let attribution = InventoryAttribution::project(project.to_string());
    store
        .commit_with_inventory(
            &head,
            0,
            "learning-current-fixture",
            &value,
            &[],
            &[ProjectionUpdate {
                key: version.clone(),
                expected_revision: 0,
                value: value.clone(),
            }],
            &[],
            &CommitInventory {
                primary: attribution.clone(),
                command: attribution.clone(),
                events: vec![],
                companions: [(version.clone(), attribution)].into(),
            },
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    let mut inspection = store
        .prepare_native_namespace_current_with_dispatch(&gate, selected.clone())
        .unwrap()
        .unwrap();
    for _ in 0..1000 {
        if inspection.progress().complete {
            break;
        }
        store
            .advance_native_namespace_current_with_dispatch(&gate, &mut inspection)
            .unwrap();
    }
    assert!(inspection.progress().complete);
    assert_eq!(
        store
            .read_native_namespace_current(selected.clone())
            .unwrap()
            .unwrap()
            .value,
        value
    );
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE projections SET value_json='{}' WHERE projection_key=?1",
            [&version],
        )
        .unwrap();
    let before = counts(&store);
    assert!(store
        .read_native_namespace_current(selected.clone())
        .is_err());
    assert!(store
        .prepare_native_namespace_current_with_dispatch(&gate, selected.clone())
        .is_err());
    assert_eq!(counts(&store), before);
}

#[test]
fn canonical_current_proof_is_project_scoped_even_when_conversation_key_matches() {
    let (_dir, store) = fixture();
    let project = Uuid::new_v4();
    let conversation = Uuid::new_v4();
    let selected = NativeNamespaceSelection::CanonicalChatEvidence {
        project,
        conversation,
    };
    let key = selected.selected().unwrap();
    let value = json!({"format":1,"receipt":{"projectId":project,"conversationId":conversation}});
    store
        .commit_with_inventory(
            &key,
            0,
            &format!("ordinary-chat.evidence:{}", Uuid::new_v4()),
            &value,
            &[],
            &[],
            &[],
            &CommitInventory::project(&project.to_string(), 0),
        )
        .unwrap();
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .begin_native_namespace_census_with_dispatch(&gate, selected.clone(), Uuid::new_v4())
        .is_err());
    let mut proof = store
        .prepare_native_namespace_current_with_dispatch(&gate, selected.clone())
        .unwrap()
        .unwrap();
    for _ in 0..500 {
        if proof.progress().complete {
            break;
        }
        store
            .advance_native_namespace_current_with_dispatch(&gate, &mut proof)
            .unwrap();
    }
    assert!(proof.progress().complete);
    assert_eq!(
        store
            .read_native_namespace_current_with_dispatch(&gate, selected)
            .unwrap()
            .unwrap()
            .value,
        value
    );
    let wrong = NativeNamespaceSelection::CanonicalChatEvidence {
        project: Uuid::new_v4(),
        conversation,
    };
    assert!(store
        .read_native_namespace_current_with_dispatch(&gate, wrong.clone())
        .is_err());
    assert!(store
        .prepare_native_namespace_current_with_dispatch(&gate, wrong)
        .is_err());
}

#[test]
fn reviewer_current_only_selectors_require_exact_project_and_native_complete_proof() {
    let (_dir, store) = fixture();
    let project = Uuid::new_v4();
    let job = Uuid::new_v4();
    let selections = [
        NativeNamespaceSelection::LearningReviewSettings { project },
        NativeNamespaceSelection::LearningReviewQuota { project },
        NativeNamespaceSelection::LearningReviewJob { project, job },
        NativeNamespaceSelection::LearningReviewScheduler,
    ];
    let gate = store.dispatch_guard().unwrap();
    let before = counts(&store);
    for selection in &selections {
        assert!(store
            .begin_native_namespace_census_with_dispatch(&gate, selection.clone(), Uuid::new_v4())
            .is_err());
        assert!(store
            .read_native_namespace_initialization_with_dispatch(
                &gate,
                selection.clone(),
                Uuid::new_v4()
            )
            .is_err());
        assert!(store
            .prepare_native_namespace_current_with_dispatch(&gate, selection.clone())
            .unwrap()
            .is_none());
    }
    assert_eq!(counts(&store), before);
    drop(gate);
    for selection in &selections {
        let mut value = json!({"format":1,"revision":1});
        if !matches!(selection, NativeNamespaceSelection::LearningReviewScheduler) {
            value["project"] = json!(project);
        }
        if matches!(
            selection,
            NativeNamespaceSelection::LearningReviewJob { .. }
        ) {
            value["original"] = json!(job);
        }
        let attribution = selection.attribution();
        store
            .commit_with_inventory(
                &selection.selected().unwrap(),
                0,
                &Uuid::new_v4().to_string(),
                &value,
                &[],
                &[],
                &[],
                &CommitInventory {
                    primary: attribution.clone(),
                    command: attribution,
                    events: vec![],
                    companions: Default::default(),
                },
            )
            .unwrap();
    }
    let gate = store.dispatch_guard().unwrap();
    let before = counts(&store);
    for selection in &selections {
        assert!(store
            .read_native_namespace_current_with_dispatch(&gate, selection.clone())
            .is_err());
    }
    for selection in &selections {
        let mut owner = store
            .prepare_native_namespace_current_with_dispatch(&gate, selection.clone())
            .unwrap()
            .unwrap();
        for _ in 0..4096 {
            if owner.progress().complete {
                break;
            }
            store
                .advance_native_namespace_current_with_dispatch(&gate, &mut owner)
                .unwrap();
        }
        assert!(owner.progress().complete);
        assert_eq!(
            store
                .read_native_namespace_current_with_dispatch(&gate, selection.clone())
                .unwrap()
                .unwrap()
                .revision,
            1
        );
    }
    assert_eq!(counts(&store), before);
    let wrong = NativeNamespaceSelection::LearningReviewJob {
        project: Uuid::new_v4(),
        job,
    };
    assert!(store
        .read_native_namespace_current_with_dispatch(&gate, wrong.clone())
        .is_err());
    assert!(store
        .prepare_native_namespace_current_with_dispatch(&gate, wrong)
        .is_err());
    // The wrong project never borrows the existing cache entry for this global
    // job key; the correctly scoped candidate remains readable.
    assert_eq!(
        store
            .read_native_namespace_current_with_dispatch(&gate, selections[2].clone())
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    assert_eq!(counts(&store), before);
}

#[test]
fn native_qualification_current_is_project_scoped_and_has_no_initializer() {
    let (directory, store) = fixture();
    let project = Uuid::new_v4();
    let qualification = Uuid::new_v4();
    let selection = NativeNamespaceSelection::NativeQualification {
        project,
        qualification,
    };
    let name = format!("native.qualification.v1.{qualification}");
    let gate = store.dispatch_guard().unwrap();
    assert!(store
        .begin_native_namespace_census_with_dispatch(&gate, selection.clone(), Uuid::new_v4())
        .is_err());
    assert!(store
        .read_native_namespace_initialization_with_dispatch(
            &gate,
            selection.clone(),
            Uuid::new_v4()
        )
        .is_err());
    assert!(store
        .prepare_native_namespace_current_with_dispatch(&gate, selection.clone())
        .unwrap()
        .is_none());
    store.commit_with_inventory_with_dispatch(&gate,&name,0,"qualification-measured",&json!({"id":qualification,"revision":1,"binding":{"projectId":project},"revoked":false}),&[],&[],&guards(),&CommitInventory::project(&project.to_string(),0)).unwrap();
    assert!(store
        .read_native_namespace_current_with_dispatch(&gate, selection.clone())
        .is_err());
    assert!(store
        .prepare_native_namespace_current_with_dispatch(
            &gate,
            NativeNamespaceSelection::NativeQualification {
                project: Uuid::new_v4(),
                qualification
            }
        )
        .is_err());
    let mut original = store
        .prepare_native_namespace_current_with_dispatch(&gate, selection.clone())
        .unwrap()
        .unwrap();
    for _ in 0..500 {
        if original.progress().complete {
            break;
        }
        store
            .advance_native_namespace_current_with_dispatch(&gate, &mut original)
            .unwrap();
    }
    assert!(original.progress().complete);
    assert_eq!(
        store
            .read_native_qualification_current_owner_with_dispatch(&gate, &original)
            .unwrap()
            .revision,
        1
    );
    assert_eq!(
        store
            .read_native_namespace_current_with_dispatch(&gate, selection.clone())
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    store.commit_with_inventory_with_dispatch(&gate,&name,1,"qualification-revoked",&json!({"id":qualification,"revision":2,"binding":{"projectId":project},"revoked":true}),&[],&[],&guards(),&CommitInventory::project(&project.to_string(),0)).unwrap();
    let current = store
        .read_native_namespace_current_with_dispatch(&gate, selection)
        .unwrap()
        .unwrap();
    assert_eq!(current.revision, 2);
    assert_eq!(current.value["revoked"], true);
    assert!(store
        .read_native_qualification_current_owner_with_dispatch(&gate, &original)
        .is_err());
    assert!(
        original.progress().complete,
        "failed historical owner validation must not reset it"
    );
    // Opening another native Store acquires the same dispatch lock. Release
    // this completed inspection's gate before testing foreign-instance refusal.
    drop(gate);
    let cold = Store::open(directory.path().join("state.db"), &KEY).unwrap();
    let cold_gate = cold.dispatch_guard().unwrap();
    assert!(cold
        .read_native_qualification_current_owner_with_dispatch(&cold_gate, &original)
        .is_err());
}

#[test]
fn valid_old_public_qualification_cannot_hide_protected_revocation() {
    for remove_newer_public in [false, true] {
        let (dir, store) = fixture();
        let project = Uuid::new_v4();
        let qualification = Uuid::new_v4();
        let selection = NativeNamespaceSelection::NativeQualification {
            project,
            qualification,
        };
        let name = format!("native.qualification.v1.{qualification}");
        let first = json!({"id":qualification,"revision":1,"binding":{"projectId":project},"revoked":false});
        store
            .commit_with_inventory(
                &name,
                0,
                "qualification-measured",
                &first,
                &[],
                &[],
                &guards(),
                &CommitInventory::project(&project.to_string(), 0),
            )
            .unwrap();
        let saved = saved_head(&store, &name);
        store.commit_with_inventory(&name,1,"qualification-revoked",&json!({"id":qualification,"revision":2,"binding":{"projectId":project},"revoked":true}),&[],&[],&guards(),&CommitInventory::project(&project.to_string(),0)).unwrap();
        // Retain a healthy later original so a missing public revocation is
        // tested inside the protected chain, not only at its terminal record.
        unrelated(&store, "after-qualification-revocation");
        {
            let c = store.lock().unwrap();
            assert_eq!(
                c.execute(
                    "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
                    params![saved.0, saved.1, name]
                )
                .unwrap(),
                1
            );
            assert_eq!(c.execute("UPDATE data_inventory_records SET origin_command_id=?1,content_hash=?2,ownership_json=?3 WHERE record_kind='projection' AND record_id=?4",params![saved.2,saved.3,saved.4,name]).unwrap(),1);
        }
        assert_eq!(saved_head(&store, &name), saved);
        if remove_newer_public {
            remove_public_original(&store, "qualification-revoked");
            assert_eq!(
                store.latest_command_id(&name).unwrap().as_deref(),
                Some("qualification-measured")
            );
        } else {
            assert_eq!(
                store.latest_command_id(&name).unwrap().as_deref(),
                Some("qualification-revoked")
            );
        }
        let c = store.lock().unwrap();
        for protected in [
            format!(
                "execution-continuity:receipt:v1:{}",
                hash(b"qualification-revoked")
            ),
            format!(
                "execution-continuity:footprint:v1:{}",
                hash(b"qualification-revoked")
            ),
        ] {
            assert_eq!(
                c.query_row(
                    "SELECT count(*) FROM commands WHERE command_id=?1",
                    [protected],
                    |r| r.get::<_, u64>(0)
                )
                .unwrap(),
                1,
                "the original protected revocation must survive the public rollback"
            );
        }
        let before = counts_from_connection(&c);
        drop(c);
        drop(store);
        let cold = Store::open(dir.path().join("state.db"), &KEY).unwrap();
        let gate = cold.dispatch_guard().unwrap();
        // An intact newer public receipt can reject the stale candidate at
        // preparation. A missing public receipt must also fail closed through
        // the protected chain; neither refusal may publish currentness.
        match cold.prepare_native_namespace_current_with_dispatch(&gate, selection.clone()) {
            Err(Error::IntegrityFailed) => {}
            Err(error) => panic!("unexpected qualification proof refusal: {error:?}"),
            Ok(None) => panic!("the retained old qualification head disappeared"),
            Ok(Some(mut owner)) => {
                let mut refused = false;
                for _ in 0..500 {
                    match cold.advance_native_namespace_current_with_dispatch(&gate, &mut owner) {
                        Ok(progress) => {
                            assert!(!progress.complete, "old valid public head became current")
                        }
                        Err(Error::IntegrityFailed) => {
                            refused = true;
                            break;
                        }
                        Err(error) => panic!("unexpected qualification proof refusal: {error:?}"),
                    }
                }
                assert!(refused);
                assert!(owner.progress().interrupted);
                assert!(!owner.progress().complete);
                assert!(cold
                    .advance_native_namespace_current_with_dispatch(&gate, &mut owner)
                    .is_err());
            }
        }
        assert!(cold
            .read_native_namespace_current_with_dispatch(&gate, selection)
            .is_err());
        assert_eq!(counts(&cold), before);
    }
}
fn counts_from_connection(c: &Connection) -> (u64, u64, u64) {
    c.query_row("SELECT (SELECT count(*) FROM commands),(SELECT count(*) FROM projections),(SELECT count(*) FROM events)",[],|r|Ok((r.get(0)?,r.get(1)?,r.get(2)?))).unwrap()
}
