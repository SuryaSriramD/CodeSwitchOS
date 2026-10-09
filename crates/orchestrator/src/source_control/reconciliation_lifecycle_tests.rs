//! Joined native recovery fixtures. All filesystem/Git state is disposable;
//! no matching metadata is interpreted as process completion or writer release.
use super::*;
use crate::project_lifecycle::project_lifecycle_key;
use codeswitch_storage::CommitInventory;

fn lost(f: &Fixture) -> ScmOperationRequest {
    let request = f.request(ScmAction::Stage {
        paths: vec!["a.txt".into()],
    });
    let prepared = f
        .service
        .prepare_source_control_operation(&f.session, &request)
        .unwrap();
    f.service
        .claim_source_control(&f.session, prepared.work.as_ref().unwrap())
        .unwrap();
    drop(prepared);
    f.service
        .source_control_owner_ended(&f.session, &f.lookup(&request))
        .unwrap();
    request
}

fn lifecycle(f: &Fixture, revision: u64, state: &str) {
    let project = f.scope.expected_project_id;
    f.service
        .store
        .commit_with_inventory(
            &project_lifecycle_key(project),
            revision,
            &format!("fixture-scm-lifecycle-{revision}"),
            &serde_json::json!({
                "schema_version": 1, "project_id": project,
                "generation": revision + 1, "state": state,
            }),
            &[],
            &[],
            &[],
            &CommitInventory::project(&project.to_string(), 0),
        )
        .unwrap();
}

fn sql(f: &Fixture) -> rusqlite::Connection {
    let connection = rusqlite::Connection::open(&f.database).unwrap();
    connection
        .pragma_update(None, "key", format!("x'{}'", "43".repeat(32)))
        .unwrap();
    connection
        .pragma_update(None, "foreign_keys", "OFF")
        .unwrap();
    connection
}

fn event_count(f: &Fixture) -> u64 {
    sql(f)
        .query_row("SELECT count(*) FROM events", [], |row| row.get(0))
        .unwrap()
}

fn record(f: &Fixture, request: &ScmOperationRequest) -> serde_json::Value {
    serde_json::to_value(load(&f.service.store, request.request_id).unwrap().unwrap()).unwrap()
}

#[test]
fn deletion_before_first_findings_refuses_without_changing_original_or_owner() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new();
        let request = lost(&f);
        lifecycle(&f, 0, state);
        let before = record(&f, &request);
        let owner =
            current(&f.service.store, &f.session).unwrap().scm_runs[&request.request_id].clone();
        let events = event_count(&f);
        assert!(f
            .service
            .reconcile_source_control_operation(&f.session, &f.lookup(&request))
            .is_err());
        assert_eq!(record(&f, &request), before);
        assert_eq!(event_count(&f), events);
        assert_eq!(
            current(&f.service.store, &f.session).unwrap().scm_runs[&request.request_id],
            owner
        );
        assert!(owner.started && owner.unknown && !owner.finished);
        assert!(reserve(&f.service.store, &f.session, &f.root).is_err());
    }
}

#[test]
fn deletion_after_original_findings_recovers_only_saved_reply_without_local_refresh() {
    for state in ["deleting", "deleted"] {
        let f = Fixture::new();
        let request = lost(&f);
        lifecycle(&f, 0, "active");
        let observed = f
            .service
            .reconcile_source_control_operation(&f.session, &f.lookup(&request))
            .unwrap();
        let before = record(&f, &request);
        let owner =
            current(&f.service.store, &f.session).unwrap().scm_runs[&request.request_id].clone();
        lifecycle(&f, 1, state);
        // Any fresh inspection would now produce different unavailable findings.
        // The deletion-fenced retry must preserve the original timestamp/digest.
        std::fs::rename(&f.root, f.root.with_extension("original")).unwrap();
        std::fs::create_dir(&f.root).unwrap();
        let events = event_count(&f);
        for _ in 0..2 {
            assert_eq!(
                f.service
                    .reconcile_source_control_operation(&f.session, &f.lookup(&request))
                    .unwrap(),
                observed
            );
        }
        assert_eq!(record(&f, &request), before);
        assert_eq!(event_count(&f), events);
        assert_eq!(
            current(&f.service.store, &f.session).unwrap().scm_runs[&request.request_id],
            owner
        );
        assert_eq!(observed.phase, ScmOperationPhase::Unknown);
        assert!(
            !observed
                .reconciliation
                .unwrap()
                .evidence
                .settlement_verified
        );
    }
}

#[test]
fn missing_lifecycle_or_original_cannot_fall_back_to_saved_findings() {
    for missing in ["lifecycle", "original"] {
        let f = Fixture::new();
        let request = lost(&f);
        f.service
            .reconcile_source_control_operation(&f.session, &f.lookup(&request))
            .unwrap();
        lifecycle(&f, 0, "deleting");
        let target = if missing == "lifecycle" {
            project_lifecycle_key(f.scope.expected_project_id)
        } else {
            key(request.request_id)
        };
        // Remove only the mutable head. All original command/inventory/continuity
        // proof remains, so missing is damage, never legacy absence or permission.
        let connection = sql(&f);
        assert_eq!(
            connection
                .execute("DELETE FROM projections WHERE projection_key=?1", [&target])
                .unwrap(),
            1
        );
        drop(connection);
        let events = event_count(&f);
        assert!(f
            .service
            .reconcile_source_control_operation(&f.session, &f.lookup(&request))
            .is_err());
        assert_eq!(event_count(&f), events);
        assert!(f.service.store.load_projection(&target).unwrap().is_none());
    }
}

#[test]
fn old_core_cannot_recover_saved_findings_or_publish_after_revocation() {
    let f = Fixture::new();
    let request = lost(&f);
    let original = f
        .service
        .reconcile_source_control_operation(&f.session, &f.lookup(&request))
        .unwrap();
    lifecycle(&f, 0, "deleting");
    let next = f.service.begin_execution_lifecycle().unwrap();
    let before = record(&f, &request);
    let events = event_count(&f);
    assert!(f
        .service
        .reconcile_source_control_operation(&f.session, &f.lookup(&request))
        .is_err());
    // New Core may read authenticated history; it cannot adopt/release the old
    // process or mint a replacement operation from that historical response.
    assert_eq!(
        f.service
            .reconcile_source_control_operation(&next, &f.lookup(&request))
            .unwrap(),
        original
    );
    assert_eq!(record(&f, &request), before);
    assert_eq!(event_count(&f), events);
    let state = current(&f.service.store, &next).unwrap();
    let owner = &state.scm_runs[&request.request_id];
    assert!(owner.started && owner.unknown && !owner.finished);
}
