use super::*;

fn sql(f: &Fixture) -> rusqlite::Connection {
    let c = rusqlite::Connection::open(&f.database).unwrap();
    c.pragma_update(None, "key", format!("x'{}'", "43".repeat(32)))
        .unwrap();
    c.pragma_update(None, "foreign_keys", "OFF").unwrap();
    c
}
fn original(f: &Fixture) -> (ScmOperationRequest, SourceControlCompletion) {
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let work = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap()
        .work
        .unwrap();
    let completion = f
        .service
        .observe_source_control_completion(&f.session, work)
        .unwrap();
    (request, completion)
}
fn indexed(f: &Fixture) -> Vec<u8> {
    let repo = git2::Repository::open(&f.root).unwrap();
    let entry = repo
        .index()
        .unwrap()
        .get_path(Path::new("a.txt"), 0)
        .unwrap();
    let content = repo.find_blob(entry.id).unwrap().content().to_vec();
    content
}

#[test]
fn failed_terminal_commit_retries_only_original_frozen_completion() {
    let f = Fixture::new();
    let (request, completion) = original(&f);
    assert_eq!(indexed(&f), b"changed\n");
    let c = sql(&f);
    c.execute_batch(&format!("CREATE TRIGGER reject_terminal BEFORE INSERT ON commands WHEN NEW.command_id = '{}' BEGIN SELECT RAISE(ABORT, 'synthetic terminal failure'); END;", command(request.request_id, 3))).unwrap();
    assert!(f
        .service
        .persist_source_control_completion(&f.session, &completion)
        .is_err());
    assert_eq!(
        load(&f.service.store, request.request_id)
            .unwrap()
            .unwrap()
            .stage,
        Stage::Started
    );
    assert!(reserve(&f.service.store, &f.session, &f.root).is_err());
    std::fs::write(f.root.join("a.txt"), "later human edit\n").unwrap();
    c.execute_batch("DROP TRIGGER reject_terminal").unwrap();
    let result = f
        .service
        .reconcile_source_control_completion(&f.session, &f.lookup(&request), &completion)
        .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Succeeded);
    assert_eq!(indexed(&f), b"changed\n", "recovery must not rerun git add");
    assert!(
        f.service
            .source_control_status(&f.session, &f.scope)
            .unwrap()
            .writable
    );
    assert!(f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap()
        .work
        .is_none());
    assert_eq!(
        f.service
            .store
            .latest_command_id(&key(request.request_id))
            .unwrap(),
        Some(command(request.request_id, 3))
    );
}

#[test]
fn lost_terminal_ack_is_exact_read_even_after_another_owner_completed() {
    let f = Fixture::new();
    let (request, completion) = original(&f);
    let done = f
        .service
        .persist_source_control_completion(&f.session, &completion)
        .unwrap();
    let later = f.request(ScmAction::Unstage {
        paths: vec!["a.txt".into()],
    });
    assert_eq!(f.run(&later).phase, ScmOperationPhase::Succeeded);
    let revision = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap()
        .revision;
    let c = sql(&f);
    let events: u64 = c
        .query_row("SELECT count(*) FROM events", [], |r| r.get(0))
        .unwrap();
    assert_eq!(
        f.service
            .reconcile_source_control_completion(&f.session, &f.lookup(&request), &completion)
            .unwrap(),
        done
    );
    assert_eq!(
        ExecutionAuthority::new(&f.service.store)
            .snapshot()
            .unwrap()
            .revision,
        revision
    );
    assert_eq!(
        c.query_row("SELECT count(*) FROM events", [], |r| r.get::<_, u64>(0))
            .unwrap(),
        events
    );
    assert_eq!(
        load(&f.service.store, request.request_id)
            .unwrap()
            .unwrap()
            .revision,
        3
    );
    assert_eq!(indexed(&f), b"original\n");
}

#[test]
fn completion_cannot_upgrade_unknown_process_outcome_even_when_index_matches() {
    use std::os::unix::fs::PermissionsExt;
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let mut work = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap()
        .work
        .unwrap();
    let wrapper = f._dir.path().join("uncertain-git");
    std::fs::write(&wrapper, "#!/bin/sh\nfor arg in \"$@\"; do\n if [ \"$arg\" = add ]; then\n  /usr/bin/git \"$@\" || exit $?\n  kill -TERM $$\n fi\ndone\nexec /usr/bin/git \"$@\"\n").unwrap();
    std::fs::set_permissions(&wrapper, std::fs::Permissions::from_mode(0o700)).unwrap();
    work.engine = GitEngine::with_executable(&wrapper).unwrap();
    let completion = f
        .service
        .observe_source_control_completion(&f.session, work)
        .unwrap();
    assert_eq!(indexed(&f), b"changed\n");
    let done = f
        .service
        .persist_source_control_completion(&f.session, &completion)
        .unwrap();
    assert_eq!(done.phase, ScmOperationPhase::Unknown);
    assert_eq!(
        f.service
            .persist_source_control_completion(&f.session, &completion)
            .unwrap(),
        done
    );
    assert!(
        !f.service
            .source_control_status(&f.session, &f.scope)
            .unwrap()
            .writable
    );
    assert!(reserve(&f.service.store, &f.session, &f.root).is_err());
}

#[test]
fn original_completion_rejects_foreign_lookup_and_restarted_core() {
    let f = Fixture::new();
    let (request, completion) = original(&f);
    for field in 0..3 {
        let mut lookup = f.lookup(&request);
        match field {
            0 => lookup.request_id = Uuid::new_v4(),
            1 => lookup.scope.expected_project_id = Uuid::new_v4(),
            _ => lookup.scope.repository_id = "foreign-copy".into(),
        }
        assert!(f
            .service
            .reconcile_source_control_completion(&f.session, &lookup, &completion)
            .is_err());
    }
    assert!(reserve(&f.service.store, &f.session, &f.root).is_err());
    let next = f.service.begin_execution_lifecycle().unwrap();
    assert!(f
        .service
        .persist_source_control_completion(&next, &completion)
        .is_err());
    assert_eq!(
        f.service
            .source_control_operation(&next, &f.lookup(&request))
            .unwrap()
            .unwrap()
            .phase,
        ScmOperationPhase::Unknown
    );
    assert!(
        !f.service
            .source_control_status(&next, &f.scope)
            .unwrap()
            .writable
    );
}

#[test]
fn missing_or_rolled_back_head_cannot_settle_a_retained_completion() {
    for damage in 0..4 {
        let f = Fixture::new();
        let (request, completion) = original(&f);
        let c = sql(&f);
        let key = key(request.request_id);
        match damage {
            0 => {
                c.execute("DELETE FROM projections WHERE projection_key=?1", [&key])
                    .unwrap();
            }
            1 => {
                c.execute("UPDATE projections SET revision=1,value_json=(SELECT projection_json FROM commands WHERE command_id=?2) WHERE projection_key=?1", rusqlite::params![key,command(request.request_id,1)]).unwrap();
            }
            2 => {
                c.execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [command(request.request_id, 2)],
                )
                .unwrap();
            }
            _ => {
                c.execute("DELETE FROM projections WHERE projection_key=?1", [&key])
                    .unwrap();
                c.execute("DELETE FROM commands WHERE projection_key=?1", [&key])
                    .unwrap();
            }
        }
        assert!(
            f.service
                .persist_source_control_completion(&f.session, &completion)
                .is_err(),
            "damage {damage}"
        );
        assert!(f
            .service
            .prepare_source_control_operation(&f.session, &request)
            .is_err());
        assert_eq!(indexed(&f), b"changed\n");
        let owner = c
            .query_row(
                "SELECT value_json FROM projections WHERE projection_key=?1",
                [execution::KEY],
                |r| r.get::<_, String>(0),
            )
            .unwrap();
        let value: serde_json::Value = serde_json::from_str(&owner).unwrap();
        assert!(
            !value.to_string().contains("\"released\""),
            "no writer released after damage"
        );
    }
}

#[test]
fn dropped_live_completion_cannot_be_reconstructed_from_matching_git_state() {
    let f = Fixture::new();
    let (request, completion) = original(&f);
    drop(completion);
    f.service
        .source_control_owner_ended(&f.session, &f.lookup(&request))
        .unwrap();
    let findings = f
        .service
        .reconcile_source_control_operation(&f.session, &f.lookup(&request))
        .unwrap();
    assert_eq!(findings.phase, ScmOperationPhase::Unknown);
    assert!(
        !findings
            .reconciliation
            .unwrap()
            .evidence
            .settlement_verified
    );
    assert!(reserve(&f.service.store, &f.session, &f.root).is_err());
    assert_eq!(indexed(&f), b"changed\n");
}

#[test]
fn prelaunch_failure_keeps_original_second_command_and_releases_only_its_owner() {
    let f = Fixture::new();
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let work = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap()
        .work
        .unwrap();
    std::fs::write(f.root.join("a.txt"), "changed before launch\n").unwrap();
    let completion = f
        .service
        .observe_source_control_completion(&f.session, work)
        .unwrap();
    let result = f
        .service
        .persist_source_control_completion(&f.session, &completion)
        .unwrap();
    assert_eq!(result.phase, ScmOperationPhase::Failed);
    assert_eq!(
        f.service
            .store
            .latest_command_id(&key(request.request_id))
            .unwrap(),
        Some(command(request.request_id, 2))
    );
    assert_eq!(
        f.service
            .persist_source_control_completion(&f.session, &completion)
            .unwrap(),
        result
    );
    assert_eq!(indexed(&f), b"original\n");
    assert!(
        f.service
            .source_control_status(&f.session, &f.scope)
            .unwrap()
            .writable
    );
}

#[test]
fn retained_completion_cannot_write_after_original_project_deletion_fence() {
    let f = Fixture::new();
    let (request, completion) = original(&f);
    let project = request.scope.expected_project_id;
    f.service.store.commit_with_inventory(
        &crate::project_lifecycle::project_lifecycle_key(project), 0,
        "synthetic-deletion-fence",
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),
        &[], &[], &[], &CommitInventory::project(&project.to_string(), 0),
    ).unwrap();
    assert!(f
        .service
        .persist_source_control_completion(&f.session, &completion)
        .is_err());
    assert_eq!(
        load(&f.service.store, request.request_id)
            .unwrap()
            .unwrap()
            .stage,
        Stage::Started
    );
    let execution = ExecutionAuthority::new(&f.service.store)
        .snapshot()
        .unwrap();
    let owner = execution.scm_runs.get(&request.request_id).unwrap();
    assert!(!owner.finished);
    assert!(owner
        .leases
        .iter()
        .all(|lease| lease.state == execution::LeaseState::Held));
    assert_eq!(indexed(&f), b"changed\n");
}

#[test]
fn missing_original_inventory_is_recovery_required_never_silently_reclassified() {
    let f = Fixture::new();
    let (request, completion) = original(&f);
    let c = sql(&f);
    c.execute(
        "DELETE FROM data_inventory_records WHERE record_kind='command' AND record_id=?1",
        [command(request.request_id, 1)],
    )
    .unwrap();
    assert!(f
        .service
        .persist_source_control_completion(&f.session, &completion)
        .is_err());
    assert!(f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .is_err());
    assert!(c
        .query_row(
            "SELECT 1 FROM commands WHERE command_id=?1",
            [command(request.request_id, 3)],
            |r| r.get::<_, u64>(0)
        )
        .is_err());
    assert_eq!(indexed(&f), b"changed\n");
}
