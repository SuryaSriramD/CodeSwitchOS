use super::*;
use crate::project_lifecycle::project_lifecycle_key;

fn fixture() -> (
    tempfile::TempDir,
    CoordinatorService,
    CoreSession,
    Uuid,
    AgentBaseline,
) {
    let directory = tempfile::tempdir().unwrap();
    let root = directory.path().join("source");
    std::fs::create_dir(&root).unwrap();
    assert!(std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(&root)
        .args(["init", "-q"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .unwrap()
        .success());
    std::fs::write(root.join("source.txt"), vec![b'x'; 2 * 1024 * 1024]).unwrap();
    let baseline = capture_baseline(&root, SnapshotLimits::default()).unwrap();
    let service = CoordinatorService::new(
        codeswitch_storage::Store::open(directory.path().join("store.db"), &[91; 32]).unwrap(),
    );
    let session = service.begin_execution_lifecycle().unwrap();
    (directory, service, session, Uuid::new_v4(), baseline)
}

fn set_lifecycle(service: &CoordinatorService, project: Uuid, revision: u64, state: &str) {
    service.store.commit_with_inventory(&project_lifecycle_key(project), revision, &Uuid::new_v4().to_string(),
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":revision+1,"state":state}),
        &[], &[], &[], &codeswitch_storage::CommitInventory::project(&project.to_string(), 0)).unwrap();
}

#[test]
fn baseline_retention_refuses_fenced_projects_before_any_chunk_or_manifest_write() {
    for state in ["deleting", "deleted"] {
        let (_directory, service, session, project, baseline) = fixture();
        let key = format!(
            "project.agent-baseline.v1.{project}.{}",
            baseline.snapshot().id()
        );
        let bytes = serde_json::to_vec(&baseline).unwrap();
        assert!(bytes.len() > 2 * 1024 * 1024);
        set_lifecycle(&service, project, 0, state);
        assert!(store_baseline(&service, &session, project, &baseline).is_err());
        assert!(service.store.load_projection(&key).unwrap().is_none());
        for (index, chunk) in bytes.chunks(2 * 1024 * 1024).enumerate() {
            let key = format!("{key}.chunk.{index}.{:x}", Sha256::digest(chunk));
            assert!(service.store.load_projection(&key).unwrap().is_none());
        }
    }
}

#[test]
fn retained_baseline_is_readable_but_cannot_be_reaffirmed_after_deletion() {
    let (_directory, service, session, project, baseline) = fixture();
    store_baseline(&service, &session, project, &baseline).unwrap();
    let key = format!(
        "project.agent-baseline.v1.{project}.{}",
        baseline.snapshot().id()
    );
    let before = service.store.load_projection(&key).unwrap().unwrap();
    set_lifecycle(&service, project, 0, "deleting");
    assert!(store_baseline(&service, &session, project, &baseline).is_err());
    let after = service.store.load_projection(&key).unwrap().unwrap();
    assert_eq!(before, after);
    assert_eq!(
        read_baseline(&service, &key, after.value)
            .unwrap()
            .snapshot()
            .id(),
        baseline.snapshot().id()
    );
}

#[test]
fn active_lifecycle_replacement_invalidates_original_baseline_write_guard() {
    let (_directory, service, session, project, baseline) = fixture();
    let original = crate::project_lifecycle::active_project_fence(&service.store, project).unwrap();
    set_lifecycle(&service, project, 0, "active");
    let gate = service.store.dispatch_guard().unwrap();
    assert!(require_baseline_lifecycle(&service, project, &original).is_err());
    let revision = check_session(&service, &session).unwrap();
    let key = format!(
        "project.agent-baseline.v1.{project}.{}",
        baseline.snapshot().id()
    );
    assert!(service
        .store
        .commit_guarded_with_dispatch(
            &gate,
            &key,
            0,
            &Uuid::new_v4().to_string(),
            &serde_json::json!({"schema":1}),
            &[],
            &[
                ProjectionGuard {
                    key: crate::execution::KEY.into(),
                    expected_revision: revision
                },
                original.projection_guard
            ]
        )
        .is_err());
    drop(gate);
    assert!(service.store.load_projection(&key).unwrap().is_none());
}

fn copy_record(project: Uuid, root: &Path) -> ManagedCopyRecord {
    ManagedCopyRecord {
        id: format!("agent:{}", Uuid::new_v4()),
        project_id: project,
        root: root.join("future-copy"),
        source_root: root.to_path_buf(),
        baseline_id: "original-baseline".into(),
        binding: None,
        repository: None,
        state: "creating".into(),
    }
}
#[test]
fn copy_catalogue_add_change_remove_and_owner_transfer_obey_all_affected_fences() {
    for mutation in 0..4 {
        let (dir, service, session, project, _) = fixture();
        let record = copy_record(project, dir.path());
        if mutation != 0 {
            update_copies(&service, &session, |c| {
                c.copies.push(record.clone());
                Ok(())
            })
            .unwrap();
        }
        let before = service.store.load_projection(COPIES).unwrap();
        set_lifecycle(&service, project, 0, "deleting");
        assert!(update_copies(&service, &session, |c| {
            match mutation {
                0 => c.copies.push(record),
                1 => c.copies[0].state = "ready".into(),
                2 => c.copies.clear(),
                _ => c.copies[0].project_id = Uuid::new_v4(),
            }
            Ok(())
        })
        .is_err());
        assert_eq!(service.store.load_projection(COPIES).unwrap(), before);
    }
}
#[test]
fn another_projects_unchanged_fenced_copy_does_not_block_an_active_project() {
    let (dir, service, session, deleted, _) = fixture();
    let active = Uuid::new_v4();
    let protected = copy_record(deleted, dir.path());
    update_copies(&service, &session, |c| {
        c.copies.push(protected.clone());
        Ok(())
    })
    .unwrap();
    set_lifecycle(&service, deleted, 0, "deleted");
    let added = copy_record(active, dir.path());
    update_copies(&service, &session, |c| {
        c.copies.push(added.clone());
        Ok(())
    })
    .unwrap();
    let all = load_copies(&service).unwrap();
    assert_eq!(all.copies.len(), 2);
    assert_eq!(
        serde_json::to_value(&all.copies[0]).unwrap(),
        serde_json::to_value(&protected).unwrap()
    );
    assert_eq!(
        serde_json::to_value(&all.copies[1]).unwrap(),
        serde_json::to_value(&added).unwrap()
    );
}

#[test]
fn new_catalogue_ownership_preserves_legacy_original_recipe_without_retrofit() {
    let (dir, service, session, project, _) = fixture();
    let record = copy_record(project, dir.path());
    let projection = serde_json::to_value(CopyCatalog {
        revision: 1,
        copies: vec![record],
    })
    .unwrap();
    let events = [NewEvent::new(
        "managed-agent-copies",
        "copyLifecycle",
        serde_json::json!({"revision":1}),
    )];
    let gate = service.store.dispatch_guard().unwrap();
    let guards = [ProjectionGuard {
        key: crate::execution::KEY.into(),
        expected_revision: check_session(&service, &session).unwrap(),
    }];
    let command = Uuid::new_v4().to_string();
    service
        .store
        .commit_guarded_with_dispatch(&gate, COPIES, 0, &command, &projection, &events, &guards)
        .unwrap();
    let original = service
        .store
        .load_command_evidence(COPIES, &command)
        .unwrap()
        .unwrap();
    let old = service
        .store
        .observe_guarded_commit_with_dispatch(
            &gate,
            COPIES,
            0,
            &command,
            &projection,
            &events,
            &guards,
        )
        .unwrap();
    let new = update_copies_with_dispatch(&service, &session, &gate, Uuid::new_v4(), |catalog| {
        catalog.copies[0].state = "ready".into();
        Ok(())
    })
    .unwrap();
    service
        .store
        .validate_guarded_commit_witness(&gate, &old)
        .unwrap();
    service
        .store
        .validate_guarded_commit_witness(&gate, &new)
        .unwrap();
    let retained = service
        .store
        .load_command_evidence(COPIES, &command)
        .unwrap()
        .unwrap();
    assert_eq!(original, retained);
    assert!(service
        .store
        .authenticated_command_projection(COPIES, &command)
        .is_err());
    assert!(
        service
            .store
            .authenticated_command_projection(COPIES, new.command_id())
            .unwrap()
            .unwrap()
            .ownership
            .application
    );
}
