use super::*;
fn append(store: &Store, project: Uuid, owner: Uuid, path: &str) -> (Uuid, String) {
    let request = Uuid::new_v4();
    let key = format!("file.entry.latest.v1.{project}.{}", "a".repeat(64));
    let command = format!("file-entry:{request}:{project}:{}:1", "a".repeat(64));
    let revision = store
        .load_projection(&key)
        .unwrap()
        .map_or(0, |p| p.revision);
    store.commit_with_inventory(&key,revision,&command,&serde_json::json!({"format":1,"view":{"request":{"projectId":project,"commandId":request,"operation":{"kind":"createFile","path":path}},"binding":{"projectId":project},"revision":1,"detail":null}}),
        &[NewEvent::new(project.to_string(),"fileEntryOperation",serde_json::json!({"commandId":request,"revision":1,"phase":"prepared","writeFenceRetained":true}))],&[],&[],&CommitInventory::project(&owner.to_string(),1)).unwrap();
    (request, command)
}
#[test]
fn file_scope_and_both_attributions_precede_ordering_and_limit() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("test.db"), &[13; 32]).unwrap();
    let project = Uuid::new_v4();
    let other = Uuid::new_v4();
    let (_, command) = append(&store, project, project, "needle-original.txt");
    append(&store, other, other, "needle-foreign.txt");
    append(&store, project, other, "needle-misattributed.txt");
    let hits = store
        .search_native_file_candidates(&project.to_string(), "needle", None, None, 1)
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].command_id, command);
    assert!(store
        .read_native_file_candidate(&other.to_string(), &hits[0].event.id, &command)
        .unwrap()
        .is_none());
    assert_eq!(
        store
            .read_native_file_candidate(&project.to_string(), &hits[0].event.id, &command)
            .unwrap()
            .unwrap()
            .event,
        hits[0].event
    );
}
#[test]
fn file_search_is_literal_with_exact_request_and_phase_filters() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("test.db"), &[14; 32]).unwrap();
    let project = Uuid::new_v4();
    let (request, command) = append(&store, project, project, "literal_%_Needle.txt");
    append(&store, project, project, "literal_XX_Needle.txt");
    let hits = store
        .search_native_file_candidates(
            &project.to_string(),
            "%_needle",
            Some(&request.to_string()),
            Some("prepared"),
            20,
        )
        .unwrap();
    assert_eq!(hits.len(), 1);
    assert_eq!(hits[0].command_id, command);
    assert!(store
        .search_native_file_candidates(&project.to_string(), "needle", None, Some("completed"), 20)
        .unwrap()
        .is_empty());
    assert!(store
        .search_native_file_candidates(&project.to_string(), "needle", None, Some("invented"), 20)
        .is_err());
    assert!(store
        .search_native_file_candidates(&project.to_string(), "  ", None, None, 20)
        .unwrap()
        .is_empty());
}

#[test]
fn recording_dates_precede_file_newest_first_limit() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("dated.db"), &[15; 32]).unwrap();
    let project = Uuid::new_v4();
    let (original, command) = append(&store, project, project, "needle-old.txt");
    append(&store, project, project, "needle-new.txt");
    // Fixed discovery fixtures only, never accepted original evidence.
    store
        .lock()
        .unwrap()
        .execute("UPDATE events SET recorded_at='2026-10-13T00:00:00Z'", [])
        .unwrap();
    store.lock().unwrap().execute("UPDATE events SET recorded_at='2026-10-12T00:00:00Z' WHERE json_extract(payload_json,'$.commandId')=?1",[original.to_string()]).unwrap();
    let dates = EvidenceSearchDates {
        from: Some("2026-10-12".into()),
        through: Some("2026-10-12".into()),
    };
    let found = store
        .search_native_file_candidates_in_dates(
            &project.to_string(),
            "needle",
            None,
            None,
            1,
            Some(&dates),
        )
        .unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].command_id, command);
}
