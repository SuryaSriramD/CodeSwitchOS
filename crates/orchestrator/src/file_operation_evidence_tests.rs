use super::*;
use crate::file_operations::evidence::*;
fn search(f: &Fixture) -> FileEvidenceSearchRequest {
    FileEvidenceSearchRequest {
        recorded_dates: None,
        project_id: f.request.project_id,
        query: "result.txt".into(),
        request_id: Some(f.request.command_id),
        phase: None,
        limit: 20,
    }
}
fn perform(f: &Fixture) {
    f.service
        .perform_file_entry(&f.session, &f.request, |root| {
            std::fs::write(
                root.join(f.request.operation.path()),
                "original native fixture",
            )
            .unwrap();
            FileEntryOutcome::Completed(f.result())
        })
        .unwrap();
}
#[test]
fn exact_file_observation_survives_later_original_and_restart_without_redispatch() {
    let f = Fixture::new();
    perform(&f);
    let result = f
        .service
        .search_file_evidence(&f.session, &search(&f))
        .unwrap();
    assert_eq!(result.matches.len(), 3);
    assert!(!result.has_more);
    assert!(!result.execution_available);
    let reference = result.matches[0].reference.clone();
    assert_eq!(result.matches[0].phase, FileEntryPhase::Completed);
    let mut later = f.request.clone();
    later.command_id = Uuid::new_v4();
    later.operation = FileEntryOperation::CreateFile {
        path: "later.txt".into(),
    };
    f.service
        .perform_file_entry(&f.session, &later, |root| {
            std::fs::write(root.join("later.txt"), "later native fixture").unwrap();
            FileEntryOutcome::Completed(FileEntryChange {
                project_id: later.project_id,
                command_id: later.command_id,
                path: "later.txt".into(),
                destination: None,
            })
        })
        .unwrap();
    let restarted = f.service.begin_execution_lifecycle().unwrap();
    let read = f
        .service
        .read_file_evidence(
            &restarted,
            &FileEvidenceReadRequest {
                reference: reference.clone(),
            },
        )
        .unwrap();
    assert_eq!(read.observation.reference, reference);
    assert_eq!(read.observation.path, "result.txt");
    assert!(!read.execution_available);
    assert_eq!(
        std::fs::read_to_string(f.dir.path().join("project/result.txt")).unwrap(),
        "original native fixture"
    );
    assert!(f
        .service
        .perform_file_entry(&restarted, &f.request, |_| panic!(
            "history must not redispatch"
        ))
        .is_ok());
}
#[test]
fn exact_file_ref_drift_and_lifecycle_fence_refuse_without_later_substitution() {
    let f = Fixture::new();
    perform(&f);
    let result = f
        .service
        .search_file_evidence(&f.session, &search(&f))
        .unwrap();
    let original = result.matches[0].reference.clone();
    for variant in 0..6 {
        let mut selected = original.clone();
        match variant {
            0 => selected.event_sequence += 1,
            1 => selected.source_digest = "0".repeat(64),
            2 => selected.request_id = Uuid::new_v4(),
            3 => selected.event_id = Uuid::new_v4(),
            4 => selected.project_id = Uuid::new_v4(),
            _ => selected.original_command_id = ":".repeat(65_536),
        };
        assert!(f
            .service
            .read_file_evidence(
                &f.session,
                &FileEvidenceReadRequest {
                    reference: selected
                }
            )
            .is_err());
    }
    let project = f.request.project_id;
    f.service.store.commit_with_inventory(&crate::project_lifecycle::project_lifecycle_key(project),0,"delete-file-evidence",&serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":"deleting"}),&[],&[],&[],&codeswitch_storage::CommitInventory::project(&project.to_string(),0)).unwrap();
    assert!(f
        .service
        .search_file_evidence(&f.session, &search(&f))
        .is_err());
    assert!(f
        .service
        .read_file_evidence(
            &f.session,
            &FileEvidenceReadRequest {
                reference: original
            }
        )
        .is_err());
}
#[test]
fn corrupted_original_or_missing_selected_event_never_becomes_valid_history() {
    for damage in 0..2 {
        let f = Fixture::new();
        perform(&f);
        let original = f
            .service
            .search_file_evidence(&f.session, &search(&f))
            .unwrap()
            .matches
            .remove(0)
            .reference;
        let connection = f.corruption_connection();
        if damage == 0 {
            connection.execute("UPDATE commands SET projection_json=json_set(projection_json,'$.view.detail','forged detail') WHERE command_id=?1",[&original.original_command_id]).unwrap();
        } else {
            connection
                .execute(
                    "DELETE FROM events WHERE event_id=?1",
                    [original.event_id.to_string()],
                )
                .unwrap();
        }
        assert!(f
            .service
            .read_file_evidence(
                &f.session,
                &FileEvidenceReadRequest {
                    reference: original
                }
            )
            .is_err());
        if damage == 0 {
            assert!(f
                .service
                .search_file_evidence(&f.session, &search(&f))
                .is_err());
        }
    }
}

#[test]
fn exact_original_recording_date_is_filtered_without_replacing_its_identity() {
    let f = Fixture::new();
    perform(&f);
    let mut request = search(&f);
    let all = f
        .service
        .search_file_evidence(&f.session, &request)
        .unwrap();
    let date = chrono::DateTime::parse_from_rfc3339(&all.matches[0].recorded_at)
        .unwrap()
        .naive_utc()
        .date();
    request.recorded_dates = Some(codeswitch_storage::EvidenceSearchDates {
        from: Some(date.to_string()),
        through: Some(date.to_string()),
    });
    let selected = f
        .service
        .search_file_evidence(&f.session, &request)
        .unwrap();
    assert_eq!(selected.matches[0].reference, all.matches[0].reference);
    let tomorrow = date.succ_opt().unwrap().to_string();
    request.recorded_dates = Some(codeswitch_storage::EvidenceSearchDates {
        from: Some(tomorrow),
        through: None,
    });
    assert!(f
        .service
        .search_file_evidence(&f.session, &request)
        .unwrap()
        .matches
        .is_empty());
}
