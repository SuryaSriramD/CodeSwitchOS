use super::*;
fn query(f: &Fixture) -> SkillSaveHistoryRequest {
    SkillSaveHistoryRequest {
        project_id: f.request.scope.expected_project_id,
        cursor: None,
    }
}
fn pages(
    service: &CoordinatorService,
    session: &CoreSession,
    mut request: SkillSaveHistoryRequest,
) -> Vec<SkillSaveHistoryEntry> {
    let mut rows = Vec::new();
    for _ in 0..100 {
        let page = service.skill_save_history(session, &request).unwrap();
        assert!(!page.complete && !page.execution_available);
        assert!(page.entries.len() <= 8);
        rows.extend(page.entries);
        let Some(cursor) = page.next_cursor else {
            return rows;
        };
        request.cursor = Some(cursor);
    }
    panic!("fixture did not finish within its own finite history");
}
#[test]
fn restart_discovers_exact_receipt_without_body_or_a_live_writer() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    let saved = owner.write_once("saved.json", success).unwrap();
    f.remove_body(&owner);
    drop(owner);
    f.fence("deleted");
    let reopened =
        CoordinatorService::new(Store::open(f.dir.path().join("skills.db"), &KEY).unwrap());
    let current = reopened.begin_execution_lifecycle().unwrap();
    let before = reopened.store.event_sequence_watermark().unwrap();
    let rows = pages(&reopened, &current, query(&f));
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].receipt.as_ref(), Some(&saved));
    assert_eq!(
        reopened
            .inspect_skill_save_history(&current, &saved.request)
            .unwrap(),
        Some(saved)
    );
    assert_eq!(reopened.store.event_sequence_watermark().unwrap(), before);
    assert!(f
        .service
        .skill_save_history(&f.session, &query(&f))
        .is_err());
}
#[test]
fn bounded_pages_pass_live_capacity_and_freeze_later_saves_out() {
    let mut f = Fixture::new();
    let mut ids = BTreeSet::new();
    for _ in 0..20 {
        f.request.save_request_id = Uuid::new_v4();
        ids.insert(f.request.save_request_id);
        let mut owner = f.owner();
        owner.retain_intent().unwrap();
        owner.cancel_before_create().unwrap();
    }
    let first = f
        .service
        .skill_save_history(&f.session, &query(&f))
        .unwrap();
    let through = first.through_sequence.clone();
    let cursor = first.next_cursor.clone().unwrap();
    let mut rows = first.entries;
    f.request.save_request_id = Uuid::new_v4();
    let mut late = f.owner();
    late.retain_intent().unwrap();
    late.cancel_before_create().unwrap();
    rows.extend(pages(
        &f.service,
        &f.session,
        SkillSaveHistoryRequest {
            project_id: f.request.scope.expected_project_id,
            cursor: Some(cursor),
        },
    ));
    assert!(rows
        .iter()
        .all(|r| r.event_sequence.parse::<u64>().unwrap() <= through.parse::<u64>().unwrap()));
    assert_eq!(
        rows.into_iter()
            .map(|r| r.receipt.unwrap().request.save_request_id)
            .collect::<BTreeSet<_>>(),
        ids
    );
    assert_eq!(pages(&f.service, &f.session, query(&f)).len(), 21);
}
#[test]
fn unrelated_project_events_advance_empty_pages_without_false_completion() {
    let f = Fixture::new();
    for n in 0..25 {
        f.service
            .store
            .commit(
                &format!("history-noise-{n}"),
                0,
                &format!("history-noise-{n}"),
                &serde_json::json!({}),
                &[NewEvent::new(
                    f.request.scope.expected_project_id.to_string(),
                    "unrelated",
                    serde_json::json!({}),
                )],
            )
            .unwrap();
    }
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    let first = f
        .service
        .skill_save_history(&f.session, &query(&f))
        .unwrap();
    assert!(first.entries.is_empty());
    assert!(first.next_cursor.is_some());
    assert!(!first.complete);
    assert_eq!(pages(&f.service, &f.session, query(&f)).len(), 1);
}
#[test]
fn retained_event_with_missing_original_head_q_or_wrong_schema_is_unavailable() {
    for damage in ["head", "q", "schema", "original"] {
        let f = Fixture::new();
        let mut owner = f.owner();
        owner.retain_intent().unwrap();
        drop(owner);
        let command = format!(
            "project-skills-export:v1:{}:{}:1",
            f.request.scope.expected_project_id, f.request.save_request_id
        );
        let c = f.connection();
        c.pragma_update(None, "foreign_keys", false).unwrap();
        let affected = match damage {
            "head" => c
                .execute(
                    "DELETE FROM projections WHERE projection_key=?1",
                    [journal::key(&f.request)],
                )
                .unwrap(),
            "q" => c
                .execute(
                    "DELETE FROM commands WHERE command_id=?1",
                    [format!(
                        "execution-continuity:receipt:v1:{}",
                        sha(command.as_bytes())
                    )],
                )
                .unwrap(),
            "original" => c
                .execute("DELETE FROM commands WHERE command_id=?1", [command])
                .unwrap(),
            _ => {
                c.pragma_update(None, "ignore_check_constraints", true)
                    .unwrap();
                c.execute(
                    "UPDATE events SET schema_version=2 WHERE kind='projectSkillsExportV1'",
                    [],
                )
                .unwrap()
            }
        };
        assert_eq!(affected, 1);
        drop(c);
        let rows = pages(&f.service, &f.session, query(&f));
        assert_eq!(rows.len(), 1);
        assert!(rows[0].unavailable);
        assert!(rows[0].receipt.is_none());
        assert!(f
            .service
            .inspect_skill_save_history(&f.session, &f.request)
            .is_err());
    }
}
#[test]
fn later_event_cannot_hide_a_missing_first_event_or_create_a_second_locator() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    owner.cancel_before_create().unwrap();
    assert_eq!(pages(&f.service, &f.session, query(&f)).len(), 1);
    let c = f.connection();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(c.execute("DELETE FROM events WHERE kind='projectSkillsExportV1' AND json_extract(payload_json,'$.revision')=1", []).unwrap(), 1);
    drop(c);
    let rows = pages(&f.service, &f.session, query(&f));
    assert_eq!(rows.len(), 1);
    assert!(rows[0].unavailable);
    assert!(rows[0].receipt.is_none());
}
#[test]
fn receipt_metadata_is_screened_and_cursor_scope_cannot_cross_projects() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    owner.write_once("original.json", success).unwrap();
    // Storage already refuses newly persisted credentials. This exercises the
    // pure egress screen without inventing an authenticated secret-bearing P.
    {
        let gate = f.service.store.dispatch_guard().unwrap();
        let mut record = journal::read(&f.service.store, &gate, &f.request)
            .unwrap()
            .unwrap();
        assert!(history::checked_status(&record).is_ok());
        record.file_name = Some("sk-proj-ABCDEFGHIJKLMNOPQRSTUVWXYZ1234567890.json".into());
        assert!(history::checked_status(&record).is_err());
    }
    let rows = pages(&f.service, &f.session, query(&f));
    assert_eq!(rows.len(), 1);
    assert!(!rows[0].unavailable);
    let mut request = query(&f);
    request.cursor = Some(SkillSaveHistoryCursor {
        project_id: Uuid::new_v4(),
        after_sequence: "0".into(),
        through_sequence: "10".into(),
    });
    assert!(f.service.skill_save_history(&f.session, &request).is_err());
    request.cursor.as_mut().unwrap().project_id = request.project_id;
    for bad in ["01", "-1", "9223372036854775808"] {
        request.cursor.as_mut().unwrap().after_sequence = bad.into();
        assert!(f.service.skill_save_history(&f.session, &request).is_err());
    }
    request.project_id = Uuid::new_v4();
    request.cursor = None;
    assert!(f.service.skill_save_history(&f.session, &request).is_err());
}
#[test]
fn lifecycle_damage_refuses_metadata_instead_of_reopening_legacy_access() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    f.fence("deleted");
    assert_eq!(pages(&f.service, &f.session, query(&f)).len(), 1);
    let c = f.connection();
    c.pragma_update(None, "foreign_keys", false).unwrap();
    assert_eq!(
        c.execute(
            "DELETE FROM projections WHERE projection_key=?1",
            [crate::project_lifecycle::project_lifecycle_key(
                f.request.scope.expected_project_id
            )]
        )
        .unwrap(),
        1
    );
    drop(c);
    assert!(f
        .service
        .skill_save_history(&f.session, &query(&f))
        .is_err());
    assert!(f
        .service
        .inspect_skill_save_history(&f.session, &f.request)
        .is_err());
}

#[test]
fn an_unrelated_primary_cannot_inject_a_second_authenticated_save_locator() {
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    let value = f
        .service
        .store
        .load_projection(&journal::key(&f.request))
        .unwrap()
        .unwrap()
        .value;
    f.service
        .store
        .commit(
            "unrelated-save-copy",
            0,
            "unrelated-save-copy",
            &serde_json::json!({}),
            &[NewEvent::new(
                f.request.scope.expected_project_id.to_string(),
                "projectSkillsExportV1",
                value,
            )],
        )
        .unwrap();
    let rows = pages(&f.service, &f.session, query(&f));
    assert_eq!(rows.len(), 2);
    assert!(rows[0].receipt.is_some());
    assert!(rows[1].unavailable && rows[1].receipt.is_none());
}
#[test]
fn removing_original_catalog_membership_refuses_history_and_exact_metadata() {
    use crate::service::projects::{OpenProjectRequest, ProjectOpenOperation};
    let f = Fixture::new();
    let mut owner = f.owner();
    owner.retain_intent().unwrap();
    let navigate = |operation| {
        let catalog = f.service.project_catalog(&f.session).unwrap();
        f.service
            .open_project_fixture(
                &f.session,
                &OpenProjectRequest {
                    command_id: Uuid::new_v4().to_string(),
                    expected_project_id: catalog.selected_project_id,
                    expected_project_revision: catalog.project_revision,
                    expected_catalog_revision: catalog.revision,
                    operation,
                },
            )
            .unwrap();
    };
    let root = f.dir.path().join("other");
    std::fs::create_dir(&root).unwrap();
    navigate(ProjectOpenOperation::Register {
        name: "Other".into(),
        root_path: root.to_string_lossy().into(),
    });
    navigate(ProjectOpenOperation::Remove {
        project_id: f.request.scope.expected_project_id,
    });
    let before = f.service.store.event_sequence_watermark().unwrap();
    assert!(f
        .service
        .skill_save_history(&f.session, &query(&f))
        .is_err());
    assert!(f
        .service
        .inspect_skill_save_history(&f.session, &f.request)
        .is_err());
    assert_eq!(f.service.store.event_sequence_watermark().unwrap(), before);
}
