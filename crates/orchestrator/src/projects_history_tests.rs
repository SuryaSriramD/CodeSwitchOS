use super::*;

/// Exercise the actual pre-inventory API/recipe. This fixture does not claim
/// that legacy heads can pass today's fresh native selection admission.
fn legacy_selection(f: &Fixture, request: &OpenProjectRequest) -> ProjectOpenReceipt {
    let active = f.service.project_active().unwrap();
    let old = f.service.project_catalog_record().unwrap();
    let old_revision = old.as_ref().map_or(0, |catalog| catalog.revision);
    let mut projects = old.map(|catalog| catalog.projects).unwrap_or_default();
    let (destination, fresh) = match &request.operation {
        ProjectOpenOperation::Register { name, root_path } => (
            Project {
                id: Uuid::new_v4().to_string(),
                name: name.clone(),
                root_path: std::fs::canonicalize(root_path)
                    .unwrap()
                    .to_str()
                    .unwrap()
                    .into(),
                created_at: chrono::Utc::now().to_rfc3339(),
            },
            true,
        ),
        ProjectOpenOperation::Select { project_id } => {
            (projects[&project_id.to_string()].clone(), false)
        }
        ProjectOpenOperation::Remove { .. } => panic!("this fixture only selects"),
    };
    assert_eq!(request.expected_catalog_revision, old_revision);
    assert_eq!(request.expected_project_revision, active.snapshot.revision);
    assert_eq!(
        request.expected_project_id,
        active
            .snapshot
            .project
            .as_ref()
            .map(|p| parse_id(&p.id).unwrap())
    );
    let mut updates = Vec::new();
    let mut guards = vec![ProjectionGuard {
        key: execution::KEY.into(),
        expected_revision: f.service.project_core(&f.session).unwrap(),
    }];
    let mut archived_digest = None;
    if let Some(leaving) = &active.snapshot.project {
        assert_ne!(leaving.id, destination.id);
        let key = archive_key(&leaving.id);
        let revision = f
            .service
            .store
            .load_projection(&key)
            .unwrap()
            .map_or(0, |p| p.revision);
        let archive = Archive {
            revision: revision + 1,
            command_id: request.command_id.clone(),
            state: active.clone(),
        };
        archived_digest = Some(digest(&archive).unwrap());
        updates.push(ProjectionUpdate {
            key,
            expected_revision: revision,
            value: json(&archive).unwrap(),
        });
    }
    let mut next = if fresh {
        StoredState {
            snapshot: AppSnapshot {
                project: Some(destination.clone()),
                ..AppSnapshot::default()
            },
            last_command_digest: String::new(),
            event_watermark: 0,
        }
    } else {
        let key = archive_key(&destination.id);
        let saved = f.service.store.load_projection(&key).unwrap().unwrap();
        let archive: Archive = serde_json::from_value(saved.value).unwrap();
        assert_eq!(archive.revision, saved.revision);
        guards.push(ProjectionGuard {
            key,
            expected_revision: saved.revision,
        });
        archive.state
    };
    next.snapshot.revision = active.snapshot.revision + 1;
    next.last_command_digest = digest(request).unwrap();
    let receipt = ProjectOpenReceipt {
        command_id: request.command_id.clone(),
        project_id: parse_id(&destination.id).unwrap(),
        project_revision: next.snapshot.revision,
        catalog_revision: old_revision + 1,
        duplicate: false,
        execution_available: false,
    };
    projects.insert(destination.id.clone(), destination);
    let catalog = Catalog {
        revision: receipt.catalog_revision,
        command_id: request.command_id.clone(),
        request_digest: digest(request).unwrap(),
        projects,
        removed_projects: BTreeMap::new(),
        receipt: receipt.clone(),
        archived_digest,
    };
    updates.push(ProjectionUpdate {
        key: PROJECTION_KEY.into(),
        expected_revision: active.snapshot.revision,
        value: json(&next).unwrap(),
    });
    let committed = f
        .service
        .store
        .commit_with_updates(
            KEY,
            old_revision,
            &request.command_id,
            &json(&catalog).unwrap(),
            &[NewEvent::new(
                "application:projects",
                "localProjectSelected",
                json(&receipt).unwrap(),
            )],
            &updates,
            &guards,
        )
        .unwrap();
    assert!(!committed.duplicate);
    receipt
}

#[test]
fn legacy_history_ack_survives_overwritten_companions_and_reopened_store() {
    let f = Fixture::new();
    let first = f.register("First");
    let saved = legacy_selection(&f, &first);
    let first_active = f
        .service
        .store
        .load_projection(PROJECTION_KEY)
        .unwrap()
        .unwrap();
    let second = f.register("Second");
    legacy_selection(&f, &second);
    let archive_key = archive_key(&saved.project_id.to_string());
    let first_archive = f
        .service
        .store
        .load_projection(&archive_key)
        .unwrap()
        .unwrap();
    assert_eq!(first_archive.value["state"], first_active.value);
    legacy_selection(&f, &f.select(saved.project_id));
    let latest = legacy_selection(&f, &f.register("Third"));
    let later_archive = f
        .service
        .store
        .load_projection(&archive_key)
        .unwrap()
        .unwrap();
    assert!(later_archive.revision > first_archive.revision);
    assert_ne!(later_archive.value["state"], first_active.value);
    let original = f
        .service
        .store
        .load_command_evidence(KEY, &first.command_id)
        .unwrap();
    std::fs::remove_dir(f.dir.path().join("First")).unwrap();
    let directory = f.dir;
    drop(f.service);
    let service = CoordinatorService::new(
        Store::open(directory.path().join("history.db"), &[41; 32]).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    let active_before = service.store.load_projection(PROJECTION_KEY).unwrap();
    let core_before = service.store.load_projection(execution::KEY).unwrap();
    let inventory_before = service
        .store
        .project_deletion_inventory(&saved.project_id.to_string())
        .unwrap();
    let recovered = service
        .project_open_receipt(&session, &first)
        .unwrap()
        .unwrap();
    assert!(recovered.duplicate);
    assert!(!recovered.execution_available);
    assert_eq!(recovered.command_id, first.command_id);
    assert_eq!(recovered.project_id, saved.project_id);
    assert_eq!(recovered.project_revision, saved.project_revision);
    assert_eq!(recovered.catalog_revision, saved.catalog_revision);
    assert!(service.open_project(&session, &first).unwrap().duplicate);
    let mut owner = service
        .prepare_project_selection(
            &session,
            &first,
            std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true)),
            std::time::Instant::now() - std::time::Duration::from_secs(1),
        )
        .unwrap();
    assert!(owner.complete());
    assert!(
        service
            .commit_project_selection(&session, &mut owner)
            .unwrap()
            .duplicate
    );
    let mut changed = first.clone();
    if let ProjectOpenOperation::Register { name, .. } = &mut changed.operation {
        *name = "Changed".into();
    }
    assert!(service.project_open_receipt(&session, &changed).is_err());
    changed = first.clone();
    changed.command_id = second.command_id;
    assert!(service.project_open_receipt(&session, &changed).is_err());
    changed.command_id = Uuid::new_v4().to_string();
    assert!(service
        .project_open_receipt(&session, &changed)
        .unwrap()
        .is_none());
    assert!(service.open_project(&session, &changed).is_err());
    assert!(service
        .store
        .read_native_desktop_selection_original(&first.command_id)
        .is_err());
    assert_eq!(
        service
            .project_catalog(&session)
            .unwrap()
            .selected_project_id,
        Some(latest.project_id)
    );
    assert_eq!(
        service.store.load_projection(PROJECTION_KEY).unwrap(),
        active_before
    );
    assert_eq!(
        service.store.load_projection(execution::KEY).unwrap(),
        core_before
    );
    assert_eq!(
        service.store.load_projection(&archive_key).unwrap(),
        Some(later_archive)
    );
    assert_eq!(
        service
            .store
            .load_command_evidence(KEY, &first.command_id)
            .unwrap(),
        original
    );
    assert_eq!(
        service
            .store
            .project_deletion_inventory(&saved.project_id.to_string())
            .unwrap(),
        inventory_before
    );
}
