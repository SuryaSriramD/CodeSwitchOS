use super::*;
use crate::{Actor, Command, Operation};
use codeswitch_storage::Store;
use std::sync::atomic::{AtomicUsize, Ordering};

struct Fixture {
    dir: tempfile::TempDir,
    service: CoordinatorService,
    session: CoreSession,
    request: FileEntryRequest,
}
impl Fixture {
    fn new() -> Self {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("project");
        std::fs::create_dir(&root).unwrap();
        let service =
            CoordinatorService::new(Store::open(dir.path().join("store.db"), &[37; 32]).unwrap());
        let session = service.begin_execution_lifecycle().unwrap();
        let snapshot = service
            .execute(Command {
                command_id: Uuid::new_v4().to_string(),
                expected_revision: 0,
                actor: Actor::User,
                operation: Operation::CreateProject {
                    name: "Files".into(),
                    root_path: root.to_string_lossy().into(),
                },
            })
            .unwrap();
        let project_id = Uuid::parse_str(&snapshot.project.unwrap().id).unwrap();
        let binding = service
            .resolve_working_copy(&session, project_id, "original")
            .unwrap()
            .binding;
        let request = FileEntryRequest {
            project_id,
            original_project_revision: snapshot.revision,
            requested_binding: Some(binding),
            command_id: Uuid::new_v4(),
            operation: FileEntryOperation::CreateFile {
                path: "result.txt".into(),
            },
        };
        Self {
            dir,
            service,
            session,
            request,
        }
    }
    fn result(&self) -> FileEntryChange {
        FileEntryChange {
            project_id: self.request.project_id,
            command_id: self.request.command_id,
            path: self.request.operation.path().into(),
            destination: None,
        }
    }
    fn inspect(&self) -> FileEntryRecovery {
        self.service
            .inspect_file_entry(
                &self.session,
                self.request.project_id,
                self.request.command_id,
            )
            .unwrap()
            .unwrap()
    }
    fn corruption_connection(&self) -> rusqlite::Connection {
        let connection = rusqlite::Connection::open(self.dir.path().join("store.db")).unwrap();
        connection
            .pragma_update(None, "key", format!("x'{}'", "25".repeat(32)))
            .unwrap();
        connection
            .pragma_update(None, "foreign_keys", "OFF")
            .unwrap();
        connection
    }
}

#[test]
fn live_non_admission_for_invalid_or_stale_input_precedes_every_durable_attempt() {
    for stale in [false, true] {
        let f = Fixture::new();
        let mut request = f.request.clone();
        if stale {
            request.original_project_revision += 1;
        } else {
            request.operation = FileEntryOperation::CreateFile {
                path: "../outside".into(),
            };
        }
        let reply = f
            .service
            .perform_file_entry_reply(&f.session, &request, |_| panic!("non-admitted effect ran"))
            .unwrap();
        let FileEntryReply::NotAdmitted {
            request: original,
            detail,
        } = reply
        else {
            panic!("expected live non-admission");
        };
        assert_eq!(digest(&original).unwrap(), digest(&request).unwrap());
        assert!(!detail.is_empty());
        assert!(f
            .service
            .inspect_file_entry(&f.session, request.project_id, request.command_id)
            .unwrap()
            .is_none());
        assert!(!ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .direct_chat_runs
            .contains_key(&request.command_id));
        // A separate valid request remains usable in the same live session.
        let valid = FileEntryRequest {
            command_id: Uuid::new_v4(),
            ..f.request.clone()
        };
        f.service
            .perform_file_entry(&f.session, &valid, |_| {
                FileEntryOutcome::Completed(FileEntryChange {
                    command_id: valid.command_id,
                    ..f.result()
                })
            })
            .unwrap();
    }
}

#[test]
fn a_failed_first_persistence_attempt_is_never_reported_as_non_admission() {
    let f = Fixture::new();
    f.corruption_connection().execute_batch("CREATE TRIGGER reject_file_intent BEFORE INSERT ON projections WHEN NEW.projection_key LIKE 'file.entry.latest.%' BEGIN SELECT RAISE(ABORT, 'injected file intent failure'); END;").unwrap();
    assert!(f
        .service
        .perform_file_entry_reply(&f.session, &f.request, |_| panic!(
            "failed persistence dispatched"
        ))
        .is_err());
    // Even a fully rolled-back empty Store cannot retroactively produce the
    // live non-admission response after a persistence attempt.
    assert!(f
        .service
        .inspect_file_entry(&f.session, f.request.project_id, f.request.command_id)
        .unwrap()
        .is_none());
}

#[test]
fn completed_result_survives_store_reopen_and_exact_retry_never_reexecutes() {
    let f = Fixture::new();
    let count = AtomicUsize::new(0);
    let done = f
        .service
        .perform_file_entry(&f.session, &f.request, |root| {
            count.fetch_add(1, Ordering::SeqCst);
            std::fs::write(root.join("result.txt"), "original").unwrap();
            FileEntryOutcome::Completed(f.result())
        })
        .unwrap();
    assert_eq!(done.phase, FileEntryPhase::Completed);
    assert!(!done.write_fence_retained);
    let request = f.request.clone();
    let db = f.dir.path().join("store.db");
    drop(f.service);
    let service = CoordinatorService::new(Store::open(db, &[37; 32]).unwrap());
    let session = service.begin_execution_lifecycle().unwrap();
    // A later writer must not prevent reading a known original result.
    let writer = service
        .reserve_working_copy_writer(
            &session,
            request.requested_binding.as_ref().unwrap(),
            Uuid::new_v4(),
        )
        .unwrap();
    let duplicate = service
        .perform_file_entry(&session, &request, |_| {
            panic!("duplicate replayed a filesystem effect")
        })
        .unwrap();
    assert_eq!(duplicate.result, done.result);
    assert!(!duplicate.original_core_matches);
    assert!(!duplicate.execution_available);
    assert_eq!(count.load(Ordering::SeqCst), 1);
    service
        .finish_direct_chat_writer(&session, &writer, true)
        .unwrap();
}

#[test]
fn changed_request_and_foreign_project_cannot_read_or_reuse_original_receipt() {
    let f = Fixture::new();
    f.service
        .perform_file_entry(&f.session, &f.request, |_| {
            FileEntryOutcome::Completed(f.result())
        })
        .unwrap();
    let mut changed = f.request.clone();
    changed.operation = FileEntryOperation::CreateDirectory {
        path: "different".into(),
    };
    assert!(f
        .service
        .perform_file_entry(&f.session, &changed, |_| panic!(
            "changed request dispatched"
        ))
        .is_err());
    assert!(f
        .service
        .inspect_file_entry(&f.session, Uuid::new_v4(), f.request.command_id)
        .is_err());
}

#[test]
fn rejection_before_effect_is_durable_and_releases_its_own_writer_only() {
    let f = Fixture::new();
    let rejected = f
        .service
        .perform_file_entry(&f.session, &f.request, |_| {
            FileEntryOutcome::Rejected("destination exists".into())
        })
        .unwrap();
    assert_eq!(rejected.phase, FileEntryPhase::Rejected);
    assert!(!rejected.write_fence_retained);
    let retry = f
        .service
        .perform_file_entry(&f.session, &f.request, |_| panic!("rejection was replayed"))
        .unwrap();
    assert_eq!(retry.detail.as_deref(), Some("destination exists"));
    let writer = f
        .service
        .reserve_working_copy_writer(
            &f.session,
            f.request.requested_binding.as_ref().unwrap(),
            Uuid::new_v4(),
        )
        .unwrap();
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
}

#[test]
fn uncertainty_blocks_future_mutations_even_when_file_contents_match() {
    let f = Fixture::new();
    let unknown = f
        .service
        .perform_file_entry(&f.session, &f.request, |root| {
            std::fs::write(root.join("result.txt"), "matching").unwrap();
            FileEntryOutcome::Uncertain("directory sync interrupted".into())
        })
        .unwrap();
    assert_eq!(unknown.phase, FileEntryPhase::Unknown);
    assert!(unknown.write_fence_retained);
    assert_eq!(
        f.service
            .latest_file_entry(&f.session, f.request.requested_binding.as_ref().unwrap())
            .unwrap()
            .unwrap()
            .request
            .command_id,
        f.request.command_id
    );
    assert!(f
        .service
        .with_working_copy_file_write(
            &f.session,
            f.request.requested_binding.as_ref().unwrap(),
            |_| Ok(())
        )
        .is_err());
    let mut fresh = f.request.clone();
    fresh.command_id = Uuid::new_v4();
    assert!(f
        .service
        .perform_file_entry(&f.session, &fresh, |_| panic!("unknown request replaced"))
        .is_err());
    let fresh_core = f.service.begin_execution_lifecycle().unwrap();
    let retry = f
        .service
        .perform_file_entry(&fresh_core, &f.request, |_| {
            panic!("unknown replayed after restart")
        })
        .unwrap();
    assert_eq!(retry.phase, FileEntryPhase::Unknown);
    assert!(retry.write_fence_retained);
}

#[test]
fn crash_after_effect_keeps_original_intent_without_inventing_result() {
    let f = Fixture::new();
    let crashed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        f.service
            .perform_file_entry(&f.session, &f.request, |root| {
                std::fs::write(root.join("result.txt"), "created before crash").unwrap();
                panic!("simulated native crash before result persistence")
            })
    }));
    assert!(crashed.is_err());
    assert_eq!(f.inspect().phase, FileEntryPhase::Running);
    assert!(f
        .service
        .with_working_copy_file_write(
            &f.session,
            f.request.requested_binding.as_ref().unwrap(),
            |_| Ok(())
        )
        .is_err());
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    let recovered = f
        .service
        .inspect_file_entry(&fresh, f.request.project_id, f.request.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.phase, FileEntryPhase::Unknown);
    assert!(recovered.result.is_none());
    assert!(recovered.write_fence_retained);
    assert!(f
        .service
        .reserve_working_copy_writer(
            &fresh,
            f.request.requested_binding.as_ref().unwrap(),
            Uuid::new_v4()
        )
        .is_err());
    f.service
        .perform_file_entry(&fresh, &f.request, |_| panic!("crashed operation replayed"))
        .unwrap();
}

#[test]
fn original_intent_and_result_have_project_inventory_and_deletion_fences() {
    let f = Fixture::new();
    f.service
        .perform_file_entry(&f.session, &f.request, |_| {
            FileEntryOutcome::Completed(f.result())
        })
        .unwrap();
    for key in [
        key(f.request.command_id),
        latest_key(f.request.requested_binding.as_ref().unwrap()).unwrap(),
    ] {
        let (_, ownership) = f
            .service
            .store
            .projection_revision_with_ownership(&key)
            .unwrap()
            .unwrap();
        assert_eq!(
            ownership,
            InventoryOwnership::project(f.request.project_id.to_string())
        );
    }
    f.service.store.commit(&crate::project_lifecycle::project_lifecycle_key(f.request.project_id), 0, "delete-fence", &serde_json::json!({"schema_version":1,"project_id":f.request.project_id,"generation":1,"state":"deleting"}), &[]).unwrap();
    assert!(f
        .service
        .inspect_file_entry(&f.session, f.request.project_id, f.request.command_id)
        .is_err());
    assert!(f
        .service
        .perform_file_entry(&f.session, &f.request, |_| panic!(
            "deleted project dispatched"
        ))
        .is_err());
}

#[test]
fn fresh_request_requires_original_selection_and_does_not_dispatch_under_another_writer() {
    let f = Fixture::new();
    let mut stale = f.request.clone();
    stale.original_project_revision += 1;
    assert!(f
        .service
        .perform_file_entry(&f.session, &stale, |_| panic!("stale request dispatched"))
        .is_err());
    let writer = f
        .service
        .reserve_working_copy_writer(
            &f.session,
            f.request.requested_binding.as_ref().unwrap(),
            Uuid::new_v4(),
        )
        .unwrap();
    let blocked = f
        .service
        .perform_file_entry(&f.session, &f.request, |_| {
            panic!("overlapping writer dispatched")
        })
        .unwrap();
    assert_eq!(blocked.phase, FileEntryPhase::Rejected);
    // Our request must not release the pre-existing writer.
    assert!(f
        .service
        .with_working_copy_file_write(
            &f.session,
            f.request.requested_binding.as_ref().unwrap(),
            |_| Ok(())
        )
        .is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &writer, true)
        .unwrap();
}

#[test]
fn observation_from_another_request_cannot_settle_a_file_writer() {
    let f = Fixture::new();
    let mut wrong = f.result();
    wrong.command_id = Uuid::new_v4();
    assert!(f
        .service
        .perform_file_entry(&f.session, &f.request, |_| FileEntryOutcome::Completed(
            wrong
        ))
        .is_err());
    assert!(f.inspect().write_fence_retained);
    assert!(f
        .service
        .with_working_copy_file_write(
            &f.session,
            f.request.requested_binding.as_ref().unwrap(),
            |_| Ok(())
        )
        .is_err());
}

#[test]
fn eligible_human_terminal_shares_create_and_rename_but_keeps_its_own_owner() {
    let f = Fixture::new();
    let binding = f.request.requested_binding.as_ref().unwrap();
    let terminal = f
        .service
        .reserve_human_working_copy_writer(&f.session, binding, Uuid::new_v4())
        .unwrap();
    let pending = f
        .service
        .reserve_native_file_writer(&f.session, binding, Uuid::new_v4())
        .unwrap();
    assert!(f
        .service
        .with_working_copy_file_write(&f.session, binding, |_| Ok(()))
        .is_err());
    assert!(f
        .service
        .reserve_human_working_copy_writer(&f.session, binding, Uuid::new_v4())
        .is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &pending, true)
        .unwrap();
    assert!(f
        .service
        .with_working_copy_file_write(&f.session, binding, |_| Ok(()))
        .is_ok());
    f.service
        .perform_file_entry(&f.session, &f.request, |root| {
            std::fs::write(root.join("result.txt"), "retained").unwrap();
            FileEntryOutcome::Completed(f.result())
        })
        .unwrap();
    let mut rename = f.request.clone();
    rename.command_id = Uuid::new_v4();
    rename.operation = FileEntryOperation::Rename {
        path: "result.txt".into(),
        destination: "renamed.txt".into(),
        expected_version: "native fixture".into(),
    };
    let result = f
        .service
        .perform_file_entry(&f.session, &rename, |root| {
            std::fs::rename(root.join("result.txt"), root.join("renamed.txt")).unwrap();
            FileEntryOutcome::Completed(FileEntryChange {
                project_id: rename.project_id,
                command_id: rename.command_id,
                path: "result.txt".into(),
                destination: Some("renamed.txt".into()),
            })
        })
        .unwrap();
    assert!(!result.write_fence_retained);
    assert!(f
        .service
        .reserve_working_copy_writer(&f.session, binding, Uuid::new_v4())
        .is_err());
    assert!(f
        .service
        .native_file_writer_release_observed(
            terminal.run_id,
            f.request.project_id,
            terminal.generation,
            f.session.generation()
        )
        .is_err());
    f.service
        .finish_direct_chat_writer(&f.session, &terminal, true)
        .unwrap();
}

#[test]
fn original_released_writer_proof_resolves_result_ack_gap_without_new_authority() {
    let f = Fixture::new();
    f.service
        .perform_file_entry(&f.session, &f.request, |_| {
            FileEntryOutcome::Completed(f.result())
        })
        .unwrap();
    // The outcome intentionally precedes the independent durable release. Its
    // original immutable record never claims the later release occurred.
    let stored = load(&f.service, f.request.project_id, f.request.command_id)
        .unwrap()
        .unwrap();
    assert!(stored.view.write_fence_retained);
    assert_eq!(stored.view.revision, 3);
    let fresh = f.service.begin_execution_lifecycle().unwrap();
    let recovered = f
        .service
        .inspect_file_entry(&fresh, f.request.project_id, f.request.command_id)
        .unwrap()
        .unwrap();
    assert_eq!(recovered.phase, FileEntryPhase::Completed);
    assert!(!recovered.write_fence_retained);
    let mut next = f.request.clone();
    next.command_id = Uuid::new_v4();
    let next_result = FileEntryChange {
        command_id: next.command_id,
        ..f.result()
    };
    f.service
        .perform_file_entry(&fresh, &next, |_| FileEntryOutcome::Completed(next_result))
        .unwrap();
    let duplicate = f
        .service
        .perform_file_entry(&fresh, &f.request, |_| panic!("known old result replayed"))
        .unwrap();
    assert_eq!(duplicate.result, Some(f.result()));
}

#[test]
fn missing_or_rolled_back_operation_head_never_becomes_an_unused_command() {
    for remove in [true, false] {
        let f = Fixture::new();
        f.service
            .perform_file_entry(&f.session, &f.request, |_| {
                FileEntryOutcome::Completed(f.result())
            })
            .unwrap();
        let connection = f.corruption_connection();
        if remove {
            connection
                .execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [key(f.request.command_id)],
                )
                .unwrap();
        } else {
            connection
                .execute(
                    "UPDATE projections SET revision=1 WHERE projection_key=?1",
                    [key(f.request.command_id)],
                )
                .unwrap();
        }
        assert!(f
            .service
            .perform_file_entry_reply(&f.session, &f.request, |_| panic!(
                "missing head caused replay"
            ))
            .is_err());
        assert!(f
            .service
            .inspect_file_entry(&f.session, f.request.project_id, f.request.command_id)
            .is_err());
        let ids = f
            .service
            .store
            .command_ids_with_prefix(&format!("file-entry:{}:", f.request.command_id), 5)
            .unwrap();
        assert_eq!(ids.len(), 3);
    }
}

#[test]
fn missing_or_rolled_back_latest_head_blocks_fresh_mutation_but_preserves_original_lookup() {
    for remove in [true, false] {
        let f = Fixture::new();
        f.service
            .perform_file_entry(&f.session, &f.request, |_| {
                FileEntryOutcome::Completed(f.result())
            })
            .unwrap();
        let primary = latest_key(f.request.requested_binding.as_ref().unwrap()).unwrap();
        let connection = f.corruption_connection();
        if remove {
            connection
                .execute("DELETE FROM projections WHERE projection_key=?1", [primary])
                .unwrap();
        } else {
            connection
                .execute(
                    "UPDATE projections SET revision=1 WHERE projection_key=?1",
                    [primary],
                )
                .unwrap();
        }
        assert_eq!(f.inspect().result, Some(f.result()));
        let mut next = f.request.clone();
        next.command_id = Uuid::new_v4();
        assert!(f
            .service
            .perform_file_entry(&f.session, &next, |_| panic!(
                "missing latest allowed new file change"
            ))
            .is_err());
    }
}

#[test]
fn retained_execution_identity_prevents_replay_when_all_earlier_file_bodies_are_removed() {
    let f = Fixture::new();
    f.service
        .perform_file_entry(&f.session, &f.request, |_| {
            FileEntryOutcome::Completed(f.result())
        })
        .unwrap();
    let later = FileEntryRequest {
        command_id: Uuid::new_v4(),
        ..f.request.clone()
    };
    f.service
        .perform_file_entry(&f.session, &later, |_| {
            FileEntryOutcome::Completed(FileEntryChange {
                command_id: later.command_id,
                ..f.result()
            })
        })
        .unwrap();
    let prefix = format!("file-entry:{}:%", f.request.command_id);
    let connection = f.corruption_connection();
    connection.execute("DELETE FROM data_inventory_references WHERE (record_kind,record_id) IN (SELECT record_kind,record_id FROM data_inventory_records WHERE origin_command_id LIKE ?1)", [&prefix]).unwrap();
    connection
        .execute(
            "DELETE FROM data_inventory_records WHERE origin_command_id LIKE ?1",
            [&prefix],
        )
        .unwrap();
    connection
        .execute(
            "DELETE FROM data_inventory_commits WHERE command_id LIKE ?1",
            [&prefix],
        )
        .unwrap();
    connection
        .execute("DELETE FROM commands WHERE command_id LIKE ?1", [&prefix])
        .unwrap();
    connection
        .execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [key(f.request.command_id)],
        )
        .unwrap();
    assert!(load(&f.service, f.request.project_id, f.request.command_id).is_err());
    let binding = f.request.requested_binding.as_ref().unwrap();
    assert!(f
        .service
        .reserve_native_file_writer(&f.session, binding, f.request.command_id)
        .is_err());
    let count = AtomicUsize::new(0);
    let mut invalid_path = f.request.clone();
    invalid_path.operation = FileEntryOperation::CreateFile {
        path: "../invalid".into(),
    };
    let mut stale = f.request.clone();
    stale.original_project_revision += 1;
    for request in [&f.request, &invalid_path, &stale] {
        // Retained native provenance prevents even a live NotAdmitted response:
        // the original may have happened before its file bodies disappeared.
        assert!(f
            .service
            .perform_file_entry_reply(&f.session, request, |_| {
                count.fetch_add(1, Ordering::SeqCst);
                FileEntryOutcome::Completed(f.result())
            })
            .is_err());
    }
    assert_eq!(count.load(Ordering::SeqCst), 0);
    assert!(f
        .service
        .store
        .command_ids_with_prefix(&format!("file-entry:{}:", f.request.command_id), 4)
        .unwrap()
        .is_empty());
    assert_eq!(
        f.service
            .latest_file_entry(&f.session, binding)
            .unwrap()
            .unwrap()
            .request
            .command_id,
        later.command_id
    );
}

#[test]
fn global_request_identity_and_bounded_original_observations_fail_closed() {
    let f = Fixture::new();
    f.service
        .perform_file_entry(&f.session, &f.request, |_| {
            FileEntryOutcome::Completed(f.result())
        })
        .unwrap();
    // Use an active, selected second project: an invalid project would fail at
    // the lifecycle guard and never exercise global request-ID authentication.
    let root = f.dir.path().join("second-project");
    std::fs::create_dir(&root).unwrap();
    let catalog = f.service.project_catalog(&f.session).unwrap();
    let second = f
        .service
        .open_project_fixture(
            &f.session,
            &crate::service::projects::OpenProjectRequest {
                command_id: Uuid::new_v4().to_string(),
                expected_project_id: catalog.selected_project_id,
                expected_project_revision: catalog.project_revision,
                expected_catalog_revision: catalog.revision,
                operation: crate::service::projects::ProjectOpenOperation::Register {
                    name: "Second".into(),
                    root_path: root.to_str().unwrap().into(),
                },
            },
        )
        .unwrap();
    let binding = f
        .service
        .resolve_working_copy(&f.session, second.project_id, "original")
        .unwrap()
        .binding;
    let mut foreign = f.request.clone();
    foreign.project_id = second.project_id;
    foreign.original_project_revision = second.project_revision;
    foreign.requested_binding = Some(binding.clone());
    assert!(f
        .service
        .perform_file_entry(&f.session, &foreign, |_| panic!(
            "foreign request id dispatched"
        ))
        .is_err());
    assert!(f
        .service
        .latest_file_entry(&f.session, &binding)
        .unwrap()
        .is_none());
    // There are three normal observations; the extra-ID read must detect an
    // unsupported fourth observation instead of silently truncating history.
    for revision in [4, 5] {
        f.service
            .store
            .commit(
                &format!("test-extra-{revision}"),
                0,
                &format!(
                    "file-entry:{}:{}:{}:{revision}",
                    f.request.command_id,
                    f.request.project_id,
                    digest(f.request.requested_binding.as_ref().unwrap()).unwrap()
                ),
                &serde_json::json!({}),
                &[],
            )
            .unwrap();
    }
    assert!(f
        .service
        .inspect_file_entry(&f.session, f.request.project_id, f.request.command_id)
        .is_err());
    assert!(f
        .service
        .perform_file_entry(&f.session, &f.request, |_| panic!(
            "overflow history dispatched"
        ))
        .is_err());
}

#[path = "file_operation_evidence_tests.rs"]
mod evidence_tests;
