use super::*;
use serde_json::json;
use std::sync::Arc;

const KEY: [u8; 32] = [42; 32];

fn sample_event(project: &str, kind: &str) -> NewEvent {
    NewEvent::new(
        project,
        kind,
        json!({"message": "verified checkpoint evidence"}),
    )
}

#[test]
fn search_kind_filters_project_and_schema_before_result_limit() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("history.db"), &KEY).unwrap();
    let mut events = vec![sample_event("a", "evidence"), sample_event("b", "evidence")];
    events.extend((0..101).map(|_| sample_event("a", "teamPlanChanged")));
    store
        .commit("state", 0, "mixed-events", &json!({}), &events)
        .unwrap();
    let unfiltered = store.search("a", "verified", 1).unwrap();
    assert_eq!(unfiltered[0].kind, "teamPlanChanged");
    let filtered = store.search_kind("a", "evidence", "verified", 1).unwrap();
    assert_eq!(filtered.len(), 1);
    assert_eq!(filtered[0].project_id, "a");
    assert_eq!(filtered[0].kind, "evidence");
    assert_eq!(filtered[0].sequence, 1);
    assert!(store
        .search_kind("a", "missing", "verified", 100)
        .unwrap()
        .is_empty());
    assert!(store
        .search_kind("a", "evidence", "verified OR missing", 100)
        .unwrap()
        .is_empty());
    assert!(store.search_kind("a", "", "verified", 1).is_err());
}

#[test]
fn database_and_wal_are_encrypted_and_wrong_key_fails() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("history.db");
    let store = Store::open(&path, &KEY).unwrap();
    let sentinel = "unique-sensitive-project-description-815784";
    store
        .commit(
            "state",
            0,
            "first",
            &json!({"objective":sentinel}),
            &[NewEvent::new("one", "message", json!({"text":sentinel}))],
        )
        .unwrap();
    fn inspect_files(path: &Path, sentinel: &str) {
        for entry in fs::read_dir(path).unwrap() {
            let entry = entry.unwrap();
            if entry.file_type().unwrap().is_dir() {
                inspect_files(&entry.path(), sentinel);
            } else {
                let bytes = fs::read(entry.path()).unwrap();
                assert!(!bytes
                    .windows(sentinel.len())
                    .any(|window| window == sentinel.as_bytes()));
            }
        }
    }
    inspect_files(directory.path(), sentinel);
    assert_ne!(&fs::read(&path).unwrap()[..16], b"SQLite format 3\0");
    let without_key = Connection::open(&path).unwrap();
    assert!(without_key
        .query_row("SELECT count(*) FROM sqlite_master", [], |r| r
            .get::<_, i64>(0))
        .is_err());
    assert!(matches!(
        Store::open(&path, &[17; 32]),
        Err(Error::UnlockFailed)
    ));
    drop(store);
    let reopened = Store::open(&path, &KEY).unwrap();
    assert_eq!(
        reopened.load_projection("state").unwrap().unwrap().value["objective"],
        sentinel
    );
    reopened.integrity_check().unwrap();
}

#[test]
fn plaintext_database_is_never_accepted_or_converted_implicitly() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("plain.db");
    let connection = Connection::open(&path).unwrap();
    connection
        .execute_batch("CREATE TABLE plain(value TEXT); INSERT INTO plain VALUES ('legacy');")
        .unwrap();
    drop(connection);
    let original = fs::read(&path).unwrap();
    assert!(matches!(Store::open(&path, &KEY), Err(Error::UnlockFailed)));
    assert_eq!(fs::read(&path).unwrap(), original);
}

#[test]
fn transactions_replay_and_acknowledgments_are_durable() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("history.db");
    let store = Store::open(&path, &KEY).unwrap();
    let result = store
        .commit(
            "state",
            0,
            "first",
            &json!({"ready":true}),
            &[
                sample_event("a", "checkpoint"),
                sample_event("b", "checkpoint"),
            ],
        )
        .unwrap();
    assert_eq!(result.revision, 1);
    assert_eq!(result.first_sequence, Some(1));
    assert_eq!(result.last_sequence, Some(2));
    let pending = store.pending_outbox(20).unwrap();
    assert_eq!(pending.len(), 2);
    assert!(store.acknowledge_outbox(&pending[0].id).unwrap());
    assert!(!store.acknowledge_outbox(&pending[0].id).unwrap());
    drop(store);
    let reopened = Store::open(&path, &KEY).unwrap();
    assert_eq!(reopened.replay("a", 0, 20).unwrap().len(), 1);
    assert_eq!(reopened.replay("b", 1, 20).unwrap()[0].sequence, 2);
    assert_eq!(reopened.pending_outbox(20).unwrap().len(), 1);
    assert_eq!(
        reopened.load_projection("state").unwrap().unwrap().revision,
        1
    );
}

#[test]
fn repeated_commands_return_original_response_and_changed_inputs_fail() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("history.db"), &KEY).unwrap();
    let original = json!({"uuid":"first-generated-id","lastCommandDigest":"input-1"});
    let events = vec![sample_event("a", "checkpoint")];
    let first = store
        .commit("state", 0, "first", &original, &events)
        .unwrap();
    store
        .commit("state", 1, "later", &json!({"uuid":"another-id"}), &[])
        .unwrap();
    let duplicate = store
        .commit("state", 0, "first", &original, &events)
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(duplicate.revision, first.revision);
    assert_eq!(
        store.load_command_projection("state", "first").unwrap(),
        Some(original)
    );
    assert_eq!(store.replay("a", 0, 20).unwrap().len(), 1);
    assert!(matches!(
        store.commit("state", 0, "first", &json!({"changed":true}), &events),
        Err(Error::IdempotencyConflict)
    ));
    assert!(matches!(
        store.load_command_projection("other", "first"),
        Err(Error::IdempotencyConflict)
    ));
    assert!(matches!(
        store.commit("state", 1, "stale", &json!({}), &events),
        Err(Error::RevisionConflict {
            expected: 1,
            actual: 2
        })
    ));
    assert!(store
        .load_command_projection("state", "stale")
        .unwrap()
        .is_none());
}

#[test]
fn failed_mid_transaction_leaves_no_events_projection_outbox_or_command() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("history.db"), &KEY).unwrap();
    store.lock().unwrap().execute_batch("CREATE TRIGGER reject_second_event BEFORE INSERT ON events WHEN NEW.kind = 'fail' BEGIN SELECT RAISE(ABORT, 'injected storage fault'); END;").unwrap();
    assert!(store
        .commit(
            "state",
            0,
            "failed-command",
            &json!({"ready":true}),
            &[sample_event("a", "first"), sample_event("a", "fail")]
        )
        .is_err());
    assert!(store.load_projection("state").unwrap().is_none());
    assert!(store
        .load_command_projection("state", "failed-command")
        .unwrap()
        .is_none());
    assert!(store.replay("a", 0, 20).unwrap().is_empty());
    assert!(store.pending_outbox(20).unwrap().is_empty());
    assert!(store.search("a", "checkpoint", 20).unwrap().is_empty());
    let success = store
        .commit(
            "state",
            0,
            "retry-new-command",
            &json!({"ready":true}),
            &[sample_event("a", "first")],
        )
        .unwrap();
    assert_eq!(success.first_sequence, Some(1));
}

#[test]
fn competing_writers_cannot_both_commit_a_stale_revision() {
    let directory = tempfile::tempdir().unwrap();
    let store = Arc::new(Store::open(directory.path().join("history.db"), &KEY).unwrap());
    let mut threads = Vec::new();
    for i in 0..8 {
        let store = Arc::clone(&store);
        threads.push(std::thread::spawn(move || {
            store.commit(
                "state",
                0,
                &format!("writer-{i}"),
                &json!({"writer":i}),
                &[sample_event("a", "checkpoint")],
            )
        }));
    }
    let results = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(store.replay("a", 0, 20).unwrap().len(), 1);
    assert_eq!(store.load_projection("state").unwrap().unwrap().revision, 1);
}

#[test]
fn separate_connections_use_database_revision_exclusion() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("history.db");
    let stores = (0..4)
        .map(|_| Store::open(&path, &KEY).unwrap())
        .collect::<Vec<_>>();
    let barrier = Arc::new(std::sync::Barrier::new(stores.len()));
    let threads = stores
        .into_iter()
        .enumerate()
        .map(|(i, store)| {
            let barrier = Arc::clone(&barrier);
            std::thread::spawn(move || {
                barrier.wait();
                store.commit(
                    "state",
                    0,
                    &format!("writer-{i}"),
                    &json!({"writer":i}),
                    &[],
                )
            })
        })
        .collect::<Vec<_>>();
    let results = threads
        .into_iter()
        .map(|thread| thread.join().unwrap())
        .collect::<Vec<_>>();
    assert_eq!(results.iter().filter(|result| result.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|result| matches!(
                result,
                Err(Error::RevisionConflict {
                    expected: 0,
                    actual: 1
                })
            ))
            .count(),
        3
    );
}

#[test]
fn search_is_literal_and_project_scoped() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("history.db"), &KEY).unwrap();
    store
        .commit(
            "state",
            0,
            "first",
            &json!({}),
            &[
                NewEvent::new("a", "message", json!({"text":"needle private alpha"})),
                NewEvent::new("b", "message", json!({"text":"needle private beta"})),
            ],
        )
        .unwrap();
    let results = store.search("a", "needle", 20).unwrap();
    assert_eq!(results.len(), 1);
    assert_eq!(results[0].project_id, "a");
    assert!(store.search("a", "beta", 20).unwrap().is_empty());
    assert!(store.search("a", "needle OR beta", 20).unwrap().is_empty());
    assert!(store
        .search("a", "\" OR project_id:b", 20)
        .unwrap()
        .is_empty());
    assert!(store.search("a", "", 20).unwrap().is_empty());
}

#[test]
fn encrypted_backup_restores_events_search_projection_and_outbox() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("history.db");
    let backup = directory.path().join("backup.db");
    let restored_path = directory.path().join("restored.db");
    let store = Store::open(&path, &KEY).unwrap();
    store
        .commit(
            "state",
            0,
            "first",
            &json!({"ready":true}),
            &[sample_event("a", "checkpoint")],
        )
        .unwrap();
    store.backup_to(&backup).unwrap();
    assert!(matches!(
        store.backup_to(&backup),
        Err(Error::DestinationExists)
    ));
    store
        .commit(
            "state",
            1,
            "after-backup",
            &json!({"ready":false}),
            &[sample_event("a", "later")],
        )
        .unwrap();
    assert!(matches!(
        Store::restore_from(&backup, &restored_path, &[9; 32]),
        Err(Error::UnlockFailed)
    ));
    assert!(!restored_path.exists());
    let restored = Store::restore_from(&backup, &restored_path, &KEY).unwrap();
    assert_eq!(
        restored.load_projection("state").unwrap().unwrap().value,
        json!({"ready":true})
    );
    assert_eq!(restored.replay("a", 0, 20).unwrap().len(), 1);
    assert_eq!(restored.search("a", "verified", 20).unwrap().len(), 1);
    assert_eq!(restored.pending_outbox(20).unwrap().len(), 1);
    restored.integrity_check().unwrap();
    assert!(matches!(
        Store::restore_from(&backup, &restored_path, &KEY),
        Err(Error::DestinationExists)
    ));
}

#[test]
fn known_secrets_are_rejected_and_explicit_redaction_is_accepted() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("history.db"), &KEY).unwrap();
    let input = json!({"objective":"use sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890", "nested":{"password":"short", "authorization":"Bearer abcdef1234567890"}});
    assert!(matches!(
        store.commit("state", 0, "first", &input, &[]),
        Err(Error::SensitiveData)
    ));
    assert!(store.load_projection("state").unwrap().is_none());
    let clean = redact_value(&input);
    assert!(!serde_json::to_string(&clean)
        .unwrap()
        .contains("ABCDEFGHIJKLMNOPQRSTUVWXYZ"));
    assert_eq!(clean["nested"]["password"], "[REDACTED]");
    store.commit("state", 0, "first", &clean, &[]).unwrap();
}

#[test]
fn blob_encryption_deduplication_and_tamper_detection() {
    let directory = tempfile::tempdir().unwrap();
    let blobs = BlobStore::open(directory.path(), &KEY).unwrap();
    let body = b"immutable repository checkpoint blob";
    let reference = blobs.put(body).unwrap();
    assert_eq!(blobs.put(body).unwrap(), reference);
    assert_eq!(blobs.get(&reference).unwrap(), body);
    let wrong_key = BlobStore::open(directory.path(), &[11; 32]).unwrap();
    assert!(matches!(
        wrong_key.get(&reference),
        Err(Error::BlobAuthenticationFailed)
    ));
    let path = directory.path().join(format!("{}.blob", reference.hash));
    let mut data = fs::read(&path).unwrap();
    assert!(!data.windows(body.len()).any(|window| window == body));
    data[25] ^= 1;
    fs::write(&path, data).unwrap();
    assert!(matches!(
        blobs.get(&reference),
        Err(Error::BlobAuthenticationFailed)
    ));
    let mut invalid = reference;
    invalid.hash = "../../escape".into();
    assert!(matches!(blobs.get(&invalid), Err(Error::InvalidInput)));
}

#[test]
fn future_schema_is_rejected_without_migration() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("history.db");
    let store = Store::open(&path, &KEY).unwrap();
    store
        .lock()
        .unwrap()
        .pragma_update(None, "user_version", SCHEMA_VERSION + 1)
        .unwrap();
    drop(store);
    assert!(matches!(
        Store::open(&path, &KEY),
        Err(Error::UnsupportedSchema {
            found,
            supported: SCHEMA_VERSION
        }) if found == SCHEMA_VERSION + 1
    ));
}

#[test]
fn guarded_commits_reject_changed_dependencies_without_events_or_receipts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("guards.db");
    let store = Store::open(&path, &KEY).unwrap();
    let other = Store::open(&path, &KEY).unwrap();
    let guard = ProjectionGuard {
        key: "authority".into(),
        expected_revision: 0,
    };
    other
        .commit("authority", 0, "revoke", &json!({"generation":1}), &[])
        .unwrap();
    let next = json!({"included":true});
    let events = vec![sample_event("project", "included")];
    assert!(matches!(
        store.commit_guarded("delivery", 0, "deliver", &next, &events, &[guard]),
        Err(Error::GuardConflict {
            expected: 0,
            actual: 1,
            ..
        })
    ));
    assert!(store.load_projection("delivery").unwrap().is_none());
    assert!(store
        .load_command_projection("delivery", "deliver")
        .unwrap()
        .is_none());
    assert!(store.replay("project", 0, 100).unwrap().is_empty());
    let guards = [ProjectionGuard {
        key: "authority".into(),
        expected_revision: 1,
    }];
    store
        .commit_guarded("delivery", 0, "deliver", &next, &events, &guards)
        .unwrap();
    assert!(
        store
            .commit_guarded("delivery", 0, "deliver", &next, &events, &guards)
            .unwrap()
            .duplicate
    );
    other
        .commit(
            "authority",
            1,
            "revoke-again",
            &json!({"generation":2}),
            &[],
        )
        .unwrap();
    assert!(matches!(
        store.commit_guarded("delivery", 0, "deliver", &next, &events, &guards),
        Err(Error::GuardConflict { .. })
    ));
    assert_eq!(store.replay("project", 0, 100).unwrap().len(), 1);
}

#[test]
fn guards_are_bounded_order_independent_and_part_of_command_identity() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("guards.db"), &KEY).unwrap();
    let a = ProjectionGuard {
        key: "account".into(),
        expected_revision: 0,
    };
    let b = ProjectionGuard {
        key: "policy".into(),
        expected_revision: 0,
    };
    let value = json!({"ready":true});
    store
        .commit_guarded("run", 0, "admit", &value, &[], &[a.clone(), b.clone()])
        .unwrap();
    assert!(
        store
            .commit_guarded("run", 0, "admit", &value, &[], &[b, a.clone()])
            .unwrap()
            .duplicate
    );
    assert!(matches!(
        store.commit_guarded("run", 0, "admit", &value, &[], std::slice::from_ref(&a)),
        Err(Error::IdempotencyConflict)
    ));
    for invalid in [
        vec![a.clone(), a.clone()],
        vec![ProjectionGuard {
            key: "run".into(),
            expected_revision: 1,
        }],
        vec![ProjectionGuard {
            key: "account".into(),
            expected_revision: u64::MAX,
        }],
        vec![a; 65],
    ] {
        assert!(matches!(
            store.commit_guarded("run", 1, "invalid", &value, &[], &invalid),
            Err(Error::InvalidInput)
        ));
    }
    assert_eq!(store.load_projection("run").unwrap().unwrap().revision, 1);
}

#[test]
fn guarded_cross_projection_races_cannot_both_commit_from_stale_reads() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("guards.db");
    let store = Store::open(&path, &KEY).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let handles: Vec<_> = [("a", "b"), ("b", "a")]
        .into_iter()
        .map(|(write, read)| {
            let independent = Store::open(&path, &KEY).unwrap();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                assert!(independent.load_projection(read).unwrap().is_none());
                barrier.wait();
                independent.commit_guarded(
                    write,
                    0,
                    write,
                    &json!({"admitted":true}),
                    &[sample_event("race", "admitted")],
                    &[ProjectionGuard {
                        key: read.into(),
                        expected_revision: 0,
                    }],
                )
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|r| r.is_ok()).count(), 1);
    assert_eq!(
        results
            .iter()
            .filter(|r| matches!(r, Err(Error::GuardConflict { .. })))
            .count(),
        1
    );
    assert_eq!(store.replay("race", 0, 10).unwrap().len(), 1);
}

fn update(key: &str, expected_revision: u64, value: Value) -> ProjectionUpdate {
    ProjectionUpdate {
        key: key.into(),
        expected_revision,
        value,
    }
}

fn assert_absent_command_effects(store: &Store, key: &str, command: &str, project: &str) {
    assert!(store.load_projection(key).unwrap().is_none());
    assert!(store
        .load_command_projection(key, command)
        .unwrap()
        .is_none());
    assert!(store.replay(project, 0, 100).unwrap().is_empty());
    assert!(store.search(project, "checkpoint", 100).unwrap().is_empty());
    assert!(store.pending_outbox(100).unwrap().is_empty());
}

#[test]
fn companion_commits_are_durable_and_retries_preserve_original_primary_response() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("companions.db");
    let store = Store::open(&path, &KEY).unwrap();
    let primary = json!({"reserved":1});
    let events = [sample_event("project", "dispatched")];
    let updates = [
        update("execution", 0, json!({"phase":"dispatched"})),
        update("approval", 0, json!({"consumed":true})),
    ];
    let guards = [ProjectionGuard {
        key: "policy".into(),
        expected_revision: 0,
    }];
    let first = store
        .commit_with_updates(
            "admission",
            0,
            "admit",
            &primary,
            &events,
            &updates,
            &guards,
        )
        .unwrap();
    assert_eq!(first.revision, 1);
    assert_eq!(first.first_sequence, Some(1));
    assert_eq!(first.last_sequence, Some(1));
    drop(store);
    let store = Store::open(&path, &KEY).unwrap();
    for companion in &updates {
        assert_eq!(
            store.load_projection(&companion.key).unwrap(),
            Some(Projection {
                revision: 1,
                value: companion.value.clone()
            })
        );
    }
    store
        .commit(
            "execution",
            1,
            "later-execution",
            &json!({"phase":"unknown"}),
            &[],
        )
        .unwrap();
    store
        .commit(
            "admission",
            1,
            "later-admission",
            &json!({"reserved":2}),
            &[],
        )
        .unwrap();
    let reordered = [updates[1].clone(), updates[0].clone()];
    let duplicate = store
        .commit_with_updates(
            "admission",
            0,
            "admit",
            &primary,
            &events,
            &reordered,
            &guards,
        )
        .unwrap();
    assert_eq!(
        duplicate,
        CommitResult {
            duplicate: true,
            ..first
        }
    );
    assert_eq!(
        store.load_command_projection("admission", "admit").unwrap(),
        Some(primary.clone())
    );
    assert_eq!(
        store.load_projection("execution").unwrap().unwrap().value,
        json!({"phase":"unknown"})
    );
    assert_eq!(
        store
            .load_projection("admission")
            .unwrap()
            .unwrap()
            .revision,
        2
    );
    assert_eq!(store.replay("project", 0, 10).unwrap().len(), 1);
    assert_eq!(store.pending_outbox(10).unwrap().len(), 1);
    assert!(matches!(
        store.load_command_projection("execution", "admit"),
        Err(Error::IdempotencyConflict)
    ));
    for altered in [
        vec![
            update("execution", 0, json!({"phase":"succeeded"})),
            updates[1].clone(),
        ],
        vec![
            update("execution", 1, updates[0].value.clone()),
            updates[1].clone(),
        ],
        vec![updates[0].clone()],
    ] {
        assert!(matches!(
            store.commit_with_updates(
                "admission",
                0,
                "admit",
                &primary,
                &events,
                &altered,
                &guards
            ),
            Err(Error::IdempotencyConflict)
        ));
    }
    store
        .commit("policy", 0, "revoke", &json!({"revision":1}), &[])
        .unwrap();
    assert!(matches!(
        store.commit_with_updates(
            "admission",
            0,
            "admit",
            &primary,
            &events,
            &updates,
            &guards
        ),
        Err(Error::GuardConflict { .. })
    ));
    store.integrity_check().unwrap();
}

#[test]
fn stale_companion_is_rejected_before_any_write() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("companions.db");
    let store = Store::open(&path, &KEY).unwrap();
    let other = Store::open(&path, &KEY).unwrap();
    other
        .commit("execution", 0, "stop", &json!({"phase":"stopped"}), &[])
        .unwrap();
    let mut boundaries = Vec::new();
    let result = store.commit_observed(
        "admission",
        0,
        "admit",
        &json!({"reserved":1}),
        &[sample_event("project", "dispatched")],
        &[
            update("approval", 0, json!({"consumed":true})),
            update("execution", 0, json!({"phase":"dispatched"})),
        ],
        &[],
        |boundary| {
            boundaries.push(boundary);
            Ok(())
        },
    );
    assert!(
        matches!(result, Err(Error::GuardConflict { key, expected:0, actual:1 }) if key == "execution")
    );
    assert_eq!(boundaries, [observation::CommitBoundary::TransactionOpened]);
    assert_absent_command_effects(&store, "admission", "admit", "project");
    assert!(store.load_projection("approval").unwrap().is_none());
    assert_eq!(
        store.load_projection("execution").unwrap().unwrap().value,
        json!({"phase":"stopped"})
    );
}

#[test]
fn second_companion_failure_rolls_back_primary_events_and_first_companion() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("companions.db");
    let store = Store::open(&path, &KEY).unwrap();
    for key in ["approval", "execution"] {
        store
            .commit(key, 0, key, &json!({"original":true}), &[])
            .unwrap();
    }
    store.lock().unwrap().execute_batch("CREATE TRIGGER reject_execution BEFORE INSERT ON projections WHEN NEW.projection_key = 'execution' BEGIN SELECT RAISE(ABORT, 'injected companion fault'); END;").unwrap();
    let updates = [
        update("approval", 1, json!({"consumed":true})),
        update("execution", 1, json!({"phase":"dispatched"})),
    ];
    assert!(matches!(
        store.commit_with_updates(
            "admission",
            0,
            "admit",
            &json!({"reserved":1}),
            &[sample_event("project", "dispatched")],
            &updates,
            &[]
        ),
        Err(Error::Database(_))
    ));
    drop(store);
    let store = Store::open(&path, &KEY).unwrap();
    assert_absent_command_effects(&store, "admission", "admit", "project");
    for key in ["approval", "execution"] {
        assert_eq!(
            store.load_projection(key).unwrap(),
            Some(Projection {
                revision: 1,
                value: json!({"original":true})
            })
        );
    }
    store
        .lock()
        .unwrap()
        .execute_batch("DROP TRIGGER reject_execution;")
        .unwrap();
    let retry = store
        .commit_with_updates(
            "admission",
            0,
            "admit",
            &json!({"reserved":1}),
            &[sample_event("project", "dispatched")],
            &updates,
            &[],
        )
        .unwrap();
    assert!(!retry.duplicate);
    assert_eq!(retry.first_sequence, Some(1));
    assert_eq!(
        store
            .load_projection("execution")
            .unwrap()
            .unwrap()
            .revision,
        2
    );
}

#[test]
fn competing_companion_updates_through_separate_stores_admit_only_one_writer() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("companions.db");
    let store = Store::open(&path, &KEY).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let handles: Vec<_> = ["worker-a", "worker-b"]
        .into_iter()
        .map(|key| {
            let separate = Store::open(&path, &KEY).unwrap();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                assert!(separate.load_projection("execution").unwrap().is_none());
                barrier.wait();
                (
                    key,
                    separate.commit_with_updates(
                        key,
                        0,
                        key,
                        &json!({"reserved":true}),
                        &[sample_event("race", "dispatched")],
                        &[update("execution", 0, json!({"writer":key}))],
                        &[],
                    ),
                )
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(
        results.iter().filter(|(_, result)| result.is_ok()).count(),
        1
    );
    for (key, result) in results {
        if result.is_ok() {
            assert_eq!(
                store.load_projection("execution").unwrap().unwrap().value["writer"],
                key
            );
            assert!(store.load_command_projection(key, key).unwrap().is_some());
        } else {
            assert!(matches!(result, Err(Error::GuardConflict { .. })));
            assert!(store.load_projection(key).unwrap().is_none());
            assert!(store.load_command_projection(key, key).unwrap().is_none());
        }
    }
    assert_eq!(store.replay("race", 0, 10).unwrap().len(), 1);
    assert_eq!(store.pending_outbox(10).unwrap().len(), 1);
}

#[test]
fn identical_companion_commands_racing_return_one_original_receipt() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("companions.db");
    let store = Store::open(&path, &KEY).unwrap();
    let barrier = Arc::new(std::sync::Barrier::new(3));
    let handles: Vec<_> = (0..2)
        .map(|_| {
            let separate = Store::open(&path, &KEY).unwrap();
            let barrier = barrier.clone();
            std::thread::spawn(move || {
                barrier.wait();
                separate
                    .commit_with_updates(
                        "admission",
                        0,
                        "admit",
                        &json!({"reserved":true}),
                        &[sample_event("race", "dispatched")],
                        &[update("execution", 0, json!({"phase":"dispatched"}))],
                        &[],
                    )
                    .unwrap()
            })
        })
        .collect();
    barrier.wait();
    let results: Vec<_> = handles.into_iter().map(|h| h.join().unwrap()).collect();
    assert_eq!(results.iter().filter(|result| result.duplicate).count(), 1);
    assert!(results
        .iter()
        .all(|result| result.revision == 1 && result.first_sequence == Some(1)));
    assert_eq!(
        store
            .load_projection("execution")
            .unwrap()
            .unwrap()
            .revision,
        1
    );
    assert_eq!(store.replay("race", 0, 10).unwrap().len(), 1);
    assert_eq!(store.pending_outbox(10).unwrap().len(), 1);
}

#[test]
fn companion_keys_revisions_counts_and_total_request_bytes_are_bounded() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("companions.db"), &KEY).unwrap();
    let guard = ProjectionGuard {
        key: "policy".into(),
        expected_revision: 0,
    };
    for updates in [
        vec![update("admission", 0, json!({}))],
        vec![update("", 0, json!({}))],
        vec![update(&"x".repeat(257), 0, json!({}))],
        vec![update("nul\0key", 0, json!({}))],
        vec![update("execution", i64::MAX as u64, json!({}))],
        vec![update("execution", u64::MAX, json!({}))],
        vec![
            update("execution", 0, json!({})),
            update("execution", 1, json!({})),
        ],
        vec![update("policy", 0, json!({}))],
        (0..62)
            .map(|i| update(&format!("part-{i}"), 0, json!({})))
            .collect(),
        (0..63)
            .map(|i| update(&format!("part-{i}"), 0, json!({})))
            .collect(),
        (0..64)
            .map(|i| update(&format!("part-{i}"), 0, json!({})))
            .collect(),
        (0..65)
            .map(|i| update(&format!("part-{i}"), 0, json!({})))
            .collect(),
        vec![update(
            "execution",
            0,
            json!({"large":"x".repeat(MAX_COMMIT_BYTES)}),
        )],
    ] {
        assert!(matches!(
            store.commit_with_updates(
                "admission",
                0,
                "admit",
                &json!({}),
                &[],
                &updates,
                std::slice::from_ref(&guard)
            ),
            Err(Error::InvalidInput)
        ));
        assert_absent_command_effects(&store, "admission", "admit", "project");
    }
    // Unsorted guards must still collide with updates correctly.
    assert!(matches!(
        store.commit_with_updates(
            "admission",
            0,
            "admit",
            &json!({}),
            &[],
            &[update("z", 0, json!({}))],
            &[
                ProjectionGuard {
                    key: "z".into(),
                    expected_revision: 0
                },
                ProjectionGuard {
                    key: "a".into(),
                    expected_revision: 0
                }
            ]
        ),
        Err(Error::InvalidInput)
    ));
    // 61 companions + one guard + protected Q head + private footprint = 64.
    let updates: Vec<_> = (0..61)
        .map(|i| update(&format!("part-{i}"), 0, json!({})))
        .collect();
    assert_eq!(updates.len() + 1 + 2, MAX_DEPENDENT_PROJECTIONS);
    store
        .commit_with_updates("admission", 0, "admit", &json!({}), &[], &updates, &[guard])
        .unwrap();
    assert!(updates.iter().all(|update| store
        .load_projection(&update.key)
        .unwrap()
        .unwrap()
        .revision
        == 1));
}

#[test]
fn companion_values_receive_the_same_secret_screen_as_primary_and_events() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("companions.db"), &KEY).unwrap();
    for sensitive in [
        json!({"password":"short"}),
        json!({"nested":[{"text":"sk-proj-abcdefghijklmnop123456789"}]}),
        json!({"api_key":"test"}),
    ] {
        assert!(matches!(
            store.commit_with_updates(
                "admission",
                0,
                "admit",
                &json!({}),
                &[sample_event("project", "dispatched")],
                &[update("execution", 0, sensitive)],
                &[]
            ),
            Err(Error::SensitiveData)
        ));
        assert_absent_command_effects(&store, "admission", "admit", "project");
        assert!(store.load_projection("execution").unwrap().is_none());
    }
    let redacted = redact_value(&json!({"password":"short"}));
    store
        .commit_with_updates(
            "admission",
            0,
            "admit",
            &json!({}),
            &[],
            &[update("execution", 0, redacted.clone())],
            &[],
        )
        .unwrap();
    assert_eq!(
        store.load_projection("execution").unwrap().unwrap().value,
        redacted
    );
}

#[test]
fn empty_companions_preserve_existing_guarded_and_unguarded_fingerprints() {
    let directory = tempfile::tempdir().unwrap();
    let store = Store::open(directory.path().join("companions.db"), &KEY).unwrap();
    let primary = json!({"ready":true});
    let events = [sample_event("project", "ready")];
    let guard = ProjectionGuard {
        key: "policy".into(),
        expected_revision: 0,
    };
    for (key, guards) in [("plain", vec![]), ("guarded", vec![guard])] {
        store
            .commit_with_updates(key, 0, key, &primary, &events, &[], &guards)
            .unwrap();
        let duplicate = if guards.is_empty() {
            store.commit(key, 0, key, &primary, &events).unwrap()
        } else {
            store
                .commit_guarded(key, 0, key, &primary, &events, &guards)
                .unwrap()
        };
        assert!(duplicate.duplicate);
        let expected_request = if guards.is_empty() {
            serde_json::to_value((key, 0_u64, &primary, &events)).unwrap()
        } else {
            serde_json::to_value(("guardedCommitV1", key, 0_u64, &primary, &events, &guards))
                .unwrap()
        };
        let expected_hash = hex::encode(Sha256::digest(
            serde_json::to_vec(&canonical_value(&expected_request)).unwrap(),
        ));
        let actual_hash: String = store
            .lock()
            .unwrap()
            .query_row(
                "SELECT request_hash FROM commands WHERE command_id = ?1",
                [key],
                |row| row.get(0),
            )
            .unwrap();
        assert_eq!(actual_hash, expected_hash);
    }
}

#[cfg(feature = "fault-injection")]
#[test]
fn companion_observer_faults_rollback_each_staging_boundary() {
    for target in 0..=4 {
        let directory = tempfile::tempdir().unwrap();
        let path = directory.path().join("companions.db");
        let store = Store::open(&path, &KEY).unwrap();
        let updates = [
            update("approval", 0, json!({"consumed":true})),
            update("execution", 0, json!({"phase":"dispatched"})),
        ];
        let mut staged = 0;
        let result = store.commit_with_updates_and_observer(
            "admission",
            0,
            "admit",
            &json!({"reserved":1}),
            &[sample_event("project", "dispatched")],
            &updates,
            &[],
            |boundary| {
                if boundary == CommitBoundary::ProjectionStaged {
                    staged += 1;
                }
                let fail = match target {
                    0 => boundary == CommitBoundary::EventsStaged,
                    1..=3 => boundary == CommitBoundary::ProjectionStaged && staged == target,
                    4 => boundary == CommitBoundary::BeforeCommit,
                    _ => unreachable!(),
                };
                if fail {
                    Err(Error::IntegrityFailed)
                } else {
                    Ok(())
                }
            },
        );
        assert!(matches!(result, Err(Error::IntegrityFailed)));
        drop(store);
        let store = Store::open(&path, &KEY).unwrap();
        assert_absent_command_effects(&store, "admission", "admit", "project");
        for update in &updates {
            assert!(store.load_projection(&update.key).unwrap().is_none());
        }
        let retry = store
            .commit_with_updates(
                "admission",
                0,
                "admit",
                &json!({"reserved":1}),
                &[sample_event("project", "dispatched")],
                &updates,
                &[],
            )
            .unwrap();
        assert!(!retry.duplicate);
        assert_eq!(retry.first_sequence, Some(1));
    }
}

#[cfg(feature = "fault-injection")]
#[test]
fn observer_compatibility_and_post_commit_errors_preserve_durable_receipts() {
    let directory = tempfile::tempdir().unwrap();
    let path = directory.path().join("companions.db");
    let store = Store::open(&path, &KEY).unwrap();
    let mut legacy_boundaries = Vec::new();
    store
        .commit_with_observer(
            "legacy",
            0,
            "legacy",
            &json!({}),
            &[sample_event("legacy-project", "ready")],
            |boundary| {
                legacy_boundaries.push(boundary);
                Ok(())
            },
        )
        .unwrap();
    assert_eq!(
        legacy_boundaries,
        [
            CommitBoundary::TransactionOpened,
            CommitBoundary::EventStaged,
            CommitBoundary::EventsStaged,
            CommitBoundary::ProjectionStaged,
            CommitBoundary::BeforeCommit,
            CommitBoundary::Committed,
        ]
    );
    let primary = json!({"reserved":true});
    let events = [sample_event("project", "dispatched")];
    let updates = [update("execution", 0, json!({"phase":"dispatched"}))];
    let result = store.commit_with_updates_and_observer(
        "admission",
        0,
        "admit",
        &primary,
        &events,
        &updates,
        &[],
        |boundary| {
            if boundary == CommitBoundary::Committed {
                Err(Error::IntegrityFailed)
            } else {
                Ok(())
            }
        },
    );
    assert!(matches!(result, Err(Error::IntegrityFailed)));
    drop(store);
    let store = Store::open(&path, &KEY).unwrap();
    assert_eq!(
        store.load_projection("admission").unwrap().unwrap().value,
        primary
    );
    assert_eq!(
        store.load_projection("execution").unwrap().unwrap().value,
        updates[0].value
    );
    assert_eq!(
        store.load_command_projection("admission", "admit").unwrap(),
        Some(primary.clone())
    );
    let duplicate = store
        .commit_with_updates("admission", 0, "admit", &primary, &events, &updates, &[])
        .unwrap();
    assert!(duplicate.duplicate);
    assert_eq!(store.replay("project", 0, 10).unwrap().len(), 1);
    assert_eq!(store.search("project", "checkpoint", 10).unwrap().len(), 1);
    assert_eq!(store.pending_outbox(10).unwrap().len(), 2);
}
