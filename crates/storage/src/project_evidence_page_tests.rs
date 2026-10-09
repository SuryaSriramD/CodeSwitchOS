use super::*;
use serde_json::json;
fn learning(store: &Store, project: Uuid, owner: Uuid) -> u64 {
    let id = Uuid::new_v4();
    let proposal = Uuid::new_v4();
    let key = format!("learning-proposal:{project}:{proposal}");
    let value = json!({"request":{"commandId":id,"reference":{"projectId":project,"proposalId":proposal,"version":1}}});
    store
        .commit_with_inventory(
            &key,
            0,
            &id.to_string(),
            &value,
            &[NewEvent::new(&key, "learningProposalStaged", value.clone())],
            &[],
            &[],
            &CommitInventory::project(&owner.to_string(), 1),
        )
        .unwrap()
        .first_sequence
        .unwrap()
}

#[test]
fn version_three_learning_selection_scopes_before_limit_and_preserves_version_two() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("learning-page.db"), &[59; 32]).unwrap();
    let project = Uuid::new_v4();
    let other = Uuid::new_v4();
    for _ in 0..19 {
        learning(&store, other, other);
        learning(&store, project, other);
    }
    let first = learning(&store, project, project);
    let chat = append(&store, project, project, "ordinaryChatEvidence", "observed");
    let second = learning(&store, project, project);
    let through = store.event_sequence_watermark().unwrap();
    learning(&store, project, project);
    let mut after = 0;
    let mut sequences = vec![];
    loop {
        let page = store
            .project_evidence_events_page_v3(&project.to_string(), after, through, 1)
            .unwrap();
        assert!(page.events.len() <= 1);
        sequences.extend(page.events.into_iter().map(|v| v.sequence));
        after = page.next_sequence;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(sequences, [first, chat, second]);
    let old = store
        .project_evidence_events_page(&project.to_string(), 0, through, 8)
        .unwrap();
    assert_eq!(
        old.events.iter().map(|v| v.sequence).collect::<Vec<_>>(),
        [chat]
    );
    assert!(!old.has_more);
}

#[test]
fn learning_selection_rejects_mismatched_primary_and_embedded_scope() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("scope.db"), &[60; 32]).unwrap();
    let project = Uuid::new_v4();
    let selected = learning(&store, project, project);
    {
        let c = store.lock().unwrap();
        c.execute(
            "UPDATE events SET project_id=?1 WHERE sequence=?2",
            params![
                format!("learning-proposal:{}:{}", Uuid::new_v4(), Uuid::new_v4()),
                selected
            ],
        )
        .unwrap();
    }
    let page = store
        .project_evidence_events_page_v3(
            &project.to_string(),
            0,
            store.event_sequence_watermark().unwrap(),
            8,
        )
        .unwrap();
    assert!(page.events.is_empty());
    assert!(!page.has_more);
    assert!(store
        .project_evidence_events_page_v3(&project.to_string(), 0, 0, 9)
        .is_err());
}
fn append(store: &Store, project: Uuid, owner: Uuid, kind: &str, check_phase: &str) -> u64 {
    let id = Uuid::new_v4().to_string();
    let label = if kind == "integrationCheckProgress" {
        format!("integration-check:{id}")
    } else {
        project.to_string()
    };
    let event = NewEvent::new(
        label,
        kind,
        json!({"request":{"commandId":id},"preparation":{"command":{"selection":{"expectedProjectId":project}}},"phase":check_phase,"results":[{"original":true}]}),
    );
    store
        .commit_with_inventory(
            &format!("page.fixture.{id}"),
            0,
            &id,
            &json!({}),
            &[event],
            &[],
            &[],
            &CommitInventory::project(&owner.to_string(), 1),
        )
        .unwrap()
        .first_sequence
        .unwrap()
}
#[test]
fn mixed_domains_page_original_sequences_after_scope_and_fixed_watermark() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("pages.db"), &[57; 32]).unwrap();
    let project = Uuid::new_v4();
    let other = Uuid::new_v4();
    let mut expected = vec![];
    for n in 0..27 {
        let kind = KINDS[n % 4];
        append(&store, other, other, kind, "observed");
        append(&store, project, other, kind, "observed");
        expected.push(append(&store, project, project, kind, "observed"));
    }
    append(
        &store,
        project,
        project,
        "integrationCheckProgress",
        "finished",
    );
    append(&store, project, project, "unselectedDomain", "observed");
    let through = store.event_sequence_watermark().unwrap();
    append(&store, project, project, KINDS[0], "observed");
    let mut after = 0;
    let mut actual = vec![];
    loop {
        let page = store
            .project_evidence_events_page(&project.to_string(), after, through, 3)
            .unwrap();
        assert!(page.events.len() <= 3);
        assert_eq!(page.through_sequence, through);
        actual.extend(page.events.into_iter().map(|row| row.sequence));
        assert!(page.next_sequence > after);
        after = page.next_sequence;
        if !page.has_more {
            break;
        }
    }
    assert_eq!(actual, expected);
    assert_eq!(after, through);
}
#[test]
fn unsupported_schema_and_unknown_owner_are_omitted_but_bounds_fail() {
    let dir = tempfile::tempdir().unwrap();
    let store = Store::open(dir.path().join("pages.db"), &[58; 32]).unwrap();
    let project = Uuid::new_v4();
    let sequence = append(&store, project, project, KINDS[0], "observed");
    {
        let connection = store.lock().unwrap();
        connection
            .pragma_update(None, "ignore_check_constraints", "ON")
            .unwrap();
        connection
            .execute(
                "UPDATE events SET schema_version=2 WHERE sequence=?1",
                [sequence],
            )
            .unwrap();
        connection
            .pragma_update(None, "ignore_check_constraints", "OFF")
            .unwrap();
    }
    store
        .commit(
            "legacy",
            0,
            "legacy",
            &json!({}),
            &[NewEvent::new(project.to_string(), KINDS[0], json!({}))],
        )
        .unwrap();
    let through = store.event_sequence_watermark().unwrap();
    let page = store
        .project_evidence_events_page(&project.to_string(), 0, through, 8)
        .unwrap();
    assert!(page.events.is_empty());
    assert!(!page.has_more);
    assert_eq!(page.next_sequence, through);
    for limit in [0, 9, usize::MAX] {
        assert!(store
            .project_evidence_events_page(&project.to_string(), 0, through, limit)
            .is_err());
    }
    assert!(store
        .project_evidence_events_page(&project.to_string(), through + 1, through, 8)
        .is_err());
}
