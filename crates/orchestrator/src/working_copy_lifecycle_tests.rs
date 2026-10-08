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
