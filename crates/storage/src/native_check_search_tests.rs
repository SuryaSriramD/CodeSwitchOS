use super::*;
use serde_json::json;

fn payload(project: Uuid, batch: Uuid, text: &str) -> Value {
    json!({"request":{"commandId":batch},"preparation":{"command":{"selection":{"expectedProjectId":project}}},"phase":"observed","results":[{"outcome":"exitZero"}],"text":text})
}
fn append(
    store: &Store,
    project: Uuid,
    batch: Uuid,
    value: Value,
    owner: Uuid,
    kind: &str,
) -> EventRecord {
    let id = Uuid::new_v4().to_string();
    store
        .commit_with_inventory(
            &id,
            0,
            &id,
            &json!({}),
            &[NewEvent::new(
                format!("integration-check:{batch}"),
                kind,
                value,
            )],
            &[],
            &[],
            &CommitInventory::project(&owner.to_string(), 1),
        )
        .unwrap();
    store
        .replay(&format!("integration-check:{batch}"), 0, 128)
        .unwrap()
        .into_iter()
        .last()
        .unwrap_or_else(|| panic!("missing event for {project}"))
}

#[test]
fn check_scope_role_and_attribution_are_applied_before_ranking_and_exact_reads() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path().join("checks.db"), &[154; 32]).unwrap();
    let project = Uuid::new_v4();
    let foreign = Uuid::new_v4();
    let batch = Uuid::new_v4();
    let wanted = append(
        &store,
        project,
        batch,
        payload(
            project,
            batch,
            "needle with many additional less relevant words",
        ),
        project,
        "integrationCheckProgress",
    );
    for index in 0..8 {
        let other = Uuid::new_v4();
        let mut value = payload(project, other, "needle");
        let (owner, kind) = match index {
            0 => {
                value["preparation"]["command"]["selection"]["expectedProjectId"] = json!(foreign);
                (project, "integrationCheckProgress")
            }
            1 => (foreign, "integrationCheckProgress"),
            2 => (project, "ordinaryChatEvidence"),
            3 => {
                value["phase"] = json!("finished");
                (project, "integrationCheckProgress")
            }
            4 => {
                value["results"] = json!([]);
                (project, "integrationCheckProgress")
            }
            5 => {
                value["results"][0]["outcome"] = json!("unknown");
                (project, "integrationCheckProgress")
            }
            6 => {
                value["request"]["commandId"] = json!(Uuid::new_v4());
                (project, "integrationCheckProgress")
            }
            _ => (project, "integrationCheckProgress"),
        };
        let decoy = append(&store, project, other, value, owner, kind);
        if index == 7 {
            store.lock().unwrap().execute("UPDATE data_inventory_records SET ownership_json=?1 WHERE record_kind='event' AND record_id=?2",params![json!({"application":true,"projects":[project]}).to_string(),decoy.sequence.to_string()]).unwrap();
        }
    }
    let scope = NativeCheckSearchScope {
        recorded_dates: None,
        batch_id: None,
        outcome: Some(NativeCheckSearchOutcome::ExitZero),
    };
    assert_eq!(
        store
            .search_native_check_events(&project.to_string(), "needle", &scope, 1)
            .unwrap(),
        vec![wanted.clone()]
    );
    assert_eq!(
        store
            .read_native_check_candidate(&project.to_string(), &batch.to_string(), &wanted.id)
            .unwrap(),
        Some(wanted.clone())
    );
    assert!(store
        .read_native_check_candidate(&foreign.to_string(), &batch.to_string(), &wanted.id)
        .unwrap()
        .is_none());
    assert!(store
        .read_native_check_candidate(
            &project.to_string(),
            &Uuid::new_v4().to_string(),
            &wanted.id
        )
        .unwrap()
        .is_none());
    assert!(store
        .search_native_check_events(&project.to_string(), "needle OR absent", &scope, 1)
        .unwrap()
        .is_empty());
}

#[test]
fn check_query_bounds_and_unknown_event_schema_never_return_partial_candidates() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path().join("checks.db"), &[155; 32]).unwrap();
    let project = Uuid::new_v4();
    let batch = Uuid::new_v4();
    let scope = NativeCheckSearchScope::default();
    let original = append(
        &store,
        project,
        batch,
        payload(project, batch, "needle"),
        project,
        "integrationCheckProgress",
    );
    for limit in [0, 22, usize::MAX] {
        assert!(store
            .search_native_check_events(&project.to_string(), "needle", &scope, limit)
            .is_err());
    }
    assert!(store
        .search_native_check_events(&project.to_string(), &"a".repeat(4097), &scope, 1)
        .is_err());
    assert!(store
        .search_native_check_events(&Uuid::nil().to_string(), "needle", &scope, 1)
        .is_err());
    assert!(store
        .search_native_check_events(
            &project.to_string(),
            "needle",
            &NativeCheckSearchScope {
                recorded_dates: None,
                batch_id: Some("not-an-original".into()),
                outcome: None
            },
            1
        )
        .is_err());
    {
        let c = store.lock().unwrap();
        c.pragma_update(None, "ignore_check_constraints", "ON")
            .unwrap();
        c.execute(
            "UPDATE events SET schema_version=2 WHERE sequence=?1",
            [original.sequence],
        )
        .unwrap();
    }
    assert!(store
        .search_native_check_events(&project.to_string(), "needle", &scope, 1)
        .unwrap()
        .is_empty());
    assert!(store
        .read_native_check_candidate(&project.to_string(), &batch.to_string(), &original.id)
        .unwrap()
        .is_none());
}

#[test]
fn oversized_selected_check_payload_is_an_error_instead_of_silent_truncation() {
    let temp = tempfile::tempdir().unwrap();
    let store = Store::open(temp.path().join("checks.db"), &[156; 32]).unwrap();
    let project = Uuid::new_v4();
    let batch = Uuid::new_v4();
    let row = append(
        &store,
        project,
        batch,
        payload(
            project,
            batch,
            &format!("needle {}", "x".repeat(1024 * 1024)),
        ),
        project,
        "integrationCheckProgress",
    );
    assert!(store
        .search_native_check_events(
            &project.to_string(),
            "needle",
            &NativeCheckSearchScope::default(),
            1
        )
        .is_err());
    assert!(store
        .read_native_check_candidate(&project.to_string(), &batch.to_string(), &row.id)
        .is_err());
}

#[test]
fn recording_dates_precede_check_ranking_and_normalize_offset_to_utc() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("dated.db"), &[155; 32]).unwrap();
    let project = Uuid::new_v4();
    let batch = Uuid::new_v4();
    let first = append(
        &store,
        project,
        batch,
        payload(project, batch, "needle with extra words"),
        project,
        "integrationCheckProgress",
    );
    let next = Uuid::new_v4();
    let decoy = append(
        &store,
        project,
        next,
        payload(project, next, "needle"),
        project,
        "integrationCheckProgress",
    );
    // Discovery fixtures only; changing public times never authenticates a receipt.
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE events SET recorded_at='2026-10-13T01:00:00+02:00' WHERE sequence=?1",
            [first.sequence],
        )
        .unwrap();
    store
        .lock()
        .unwrap()
        .execute(
            "UPDATE events SET recorded_at='2026-10-13T00:00:00Z' WHERE sequence=?1",
            [decoy.sequence],
        )
        .unwrap();
    let scope = NativeCheckSearchScope {
        recorded_dates: Some(EvidenceSearchDates {
            from: Some("2026-10-12".into()),
            through: Some("2026-10-12".into()),
        }),
        ..Default::default()
    };
    let found = store
        .search_native_check_events(&project.to_string(), "needle", &scope, 1)
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].sequence, first.sequence);
}
