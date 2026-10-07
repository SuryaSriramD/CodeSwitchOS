use super::*;
use codeswitch_storage::InventoryOwnership;

#[test]
fn fresh_registration_has_exact_original_association_and_project_events() {
    let f = Fixture::new();
    let conversation = Uuid::new_v4().to_string();
    let (writer, handle) = f.run(&conversation);
    let command = association::command(handle.run_id);
    let store = &f.service.store;
    let proof = store
        .authenticated_command_projection(RECEIPT_KEY, &command)
        .unwrap()
        .unwrap();
    assert!(proof.ownership.application);
    assert!(proof.ownership.projects.is_empty());
    let original = store
        .load_command_evidence(RECEIPT_KEY, &command)
        .unwrap()
        .unwrap();
    let receipt: ActivityCommitReceipt =
        serde_json::from_value(original.projection.clone()).unwrap();
    assert_eq!(receipt.event_count, original.events.len());
    assert_eq!(original.events.len(), 2);
    let retained = store
        .replay(&association::stream(handle.run_id), 0, 2)
        .unwrap();
    assert_eq!(retained.len(), 1);
    let original_association: association::OriginalAssociation =
        serde_json::from_value(retained[0].payload.clone()).unwrap();
    assert_eq!(original_association.run_id, handle.run_id);
    assert_eq!(original_association.project_id, f.project);
    assert_eq!(original_association.conversation_id, conversation);
    assert_eq!(original_association.working_copy, writer.working_copy);
    assert_eq!(original_association.core_instance, f.session.instance());
    assert_eq!(original_association.core_generation, f.session.generation());
    for event in &original.events {
        assert_eq!(
            store.event_ownership(event.sequence).unwrap(),
            Some(InventoryOwnership::project(f.project.to_string()))
        );
    }
    assert!(association::require_unused(store, handle.run_id).is_err());
    assert!(f
        .service
        .try_start_project_run(&f.session, &handle)
        .unwrap());
    assert_eq!(
        original,
        store
            .load_command_evidence(RECEIPT_KEY, &command)
            .unwrap()
            .unwrap()
    );
    assert_eq!(
        store
            .replay(&association::stream(handle.run_id), 0, 2)
            .unwrap(),
        retained
    );
    assert_eq!(
        f.service
            .read_project_activity_evidence(&f.session, f.project, 0, 100)
            .unwrap()
            .entries
            .len(),
        2
    );
    let anchored = store
        .authenticated_projection_from_latest_primary(RECEIPT_KEY, KEY)
        .unwrap();
    assert_eq!(
        anchored.projection().value,
        serde_json::to_value(load(&f.service).unwrap()).unwrap()
    );
}

#[test]
fn inventory_keeps_shared_registry_application_owned_without_a_64_project_cap() {
    let events: Vec<_> = (0..65)
        .map(|_| {
            let project = Uuid::new_v4();
            NewEvent::new(
                format!("project-activity:{project}"),
                "projectActivity",
                serde_json::to_value(ProjectActivityEvent {
                    id: Uuid::new_v4(),
                    project_id: project,
                    sequence: 1,
                    run_id: None,
                    kind: ActivityKind::Decision,
                    text: "kept".into(),
                    affected_paths: vec![],
                    evidence_refs: vec![],
                    recorded_at: "fixed".into(),
                })
                .unwrap(),
            )
        })
        .collect();
    let inventory = activity_inventory(&events).unwrap();
    assert!(inventory.primary.ownership.application);
    assert!(inventory.primary.ownership.projects.is_empty());
    assert_eq!(inventory.events.len(), 65);
    for (event, owner) in events.iter().zip(&inventory.events) {
        assert!(!owner.ownership.application);
        assert_eq!(
            owner.ownership.projects,
            vec![event.payload["projectId"].as_str().unwrap().to_owned()]
        );
    }
}

#[test]
fn wrong_scope_or_multiple_registration_events_fail_before_commit() {
    let f = Fixture::new();
    let (_, handle) = f.run("original");
    let state = load(&f.service).unwrap();
    let event = association::event(&state.runs[&handle.run_id]).unwrap();
    let mut wrong_stream = event.clone();
    wrong_stream.project_id = association::stream(Uuid::new_v4());
    assert!(activity_inventory(&[wrong_stream]).is_err());
    let mut wrong_project = event.clone();
    wrong_project.payload["projectId"] = serde_json::json!(Uuid::new_v4());
    assert!(activity_inventory(&[wrong_project]).is_err());
    assert!(association::registration_command(&[event.clone(), event]).is_err());
}

#[test]
fn later_inventoried_activity_does_not_backfill_legacy_registration() {
    let f = Fixture::new();
    let mut state = load(&f.service).unwrap();
    let run_id = Uuid::new_v4();
    let copy = f
        .service
        .resolve_working_copy(&f.session, f.project, "original")
        .unwrap()
        .binding;
    state.runs.insert(
        run_id,
        ProjectRun {
            run_id,
            project_id: f.project,
            conversation_id: "legacy".into(),
            task_id: None,
            parent_run_id: None,
            provider: Provider::Codex,
            working_copy: copy,
            objective: "legacy".into(),
            depends_on: vec![],
            parallel_enabled: false,
            phase: RunPhase::Completed,
            latest_progress: String::new(),
            affected_paths: vec![],
            created_order: 1,
            delivered_through_sequence: 0,
            acknowledged_through_sequence: 0,
            delivery: None,
            baseline_id: None,
            core_instance: f.session.instance(),
            core_generation: f.session.generation(),
        },
    );
    state.order = 1;
    legacy_activity_commit(&f, &mut state, "legacy-association-fixture");
    let original = evidence_value(&f.service.store, KEY, "legacy-association-fixture");
    mutate(&f.service, &f.session, |state| {
        append(
            state,
            f.project,
            None,
            progress(ActivityKind::Decision, "fresh observation"),
        )
    })
    .unwrap();
    assert_eq!(
        original,
        evidence_value(&f.service.store, KEY, "legacy-association-fixture")
    );
    assert!(f
        .service
        .store
        .authenticated_command_projection(KEY, "legacy-association-fixture")
        .is_err());
    assert!(f
        .service
        .store
        .replay(&association::stream(run_id), 0, 2)
        .unwrap()
        .is_empty());
    assert!(f
        .service
        .store
        .authenticated_command_projection(RECEIPT_KEY, &association::command(run_id))
        .unwrap()
        .is_none());
    assert!(f
        .service
        .store
        .authenticated_projection_from_latest_primary(RECEIPT_KEY, KEY)
        .is_ok());
}

#[test]
fn retained_generic_or_rolled_back_registration_cannot_be_reused() {
    let f = Fixture::new();
    let (_, handle) = f.run("original");
    let mut state = load(&f.service).unwrap();
    state.runs.remove(&handle.run_id);
    legacy_activity_commit(&f, &mut state, "rolled-back-registry-fixture");
    assert!(association::require_unused(&f.service.store, handle.run_id).is_err());
    let unproven = Uuid::new_v4();
    let revision = f
        .service
        .store
        .load_projection(RECEIPT_KEY)
        .unwrap()
        .unwrap()
        .revision;
    f.service
        .store
        .commit(
            RECEIPT_KEY,
            revision,
            &association::command(unproven),
            &serde_json::json!({"unproven":true}),
            &[],
        )
        .unwrap();
    assert!(association::require_unused(&f.service.store, unproven).is_err());
}
