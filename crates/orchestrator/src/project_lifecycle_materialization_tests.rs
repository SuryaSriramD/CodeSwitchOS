use super::*;
use codeswitch_storage::{CommitInventory, Store};
use codeswitch_workspace::{
    agent_copy::capture_baseline, RetainedSnapshotMaterializer, SnapshotLimits,
    SnapshotMaterializationPolicy, VolumeOperationOptions,
};
use std::{cell::Cell, fs::File, os::fd::AsFd};

fn fixture() -> (tempfile::TempDir, CoordinatorService, CoreSession, Uuid) {
    let dir = tempfile::tempdir().unwrap();
    let service =
        CoordinatorService::new(Store::open(dir.path().join("fixture.db"), &[104; 32]).unwrap());
    let core = service.begin_execution_lifecycle().unwrap();
    (dir, service, core, Uuid::new_v4())
}
fn fence(service: &CoordinatorService, project: Uuid, state: &str) {
    service.store.commit_with_inventory(&project_lifecycle_key(project),0,&Uuid::new_v4().to_string(),
        &serde_json::json!({"schema_version":1,"project_id":project,"generation":1,"state":state}),
        &[],&[],&[],&CommitInventory::project(&project.to_string(),0)).unwrap();
}
#[test]
fn original_mutation_gate_refuses_every_lifecycle_replacement_and_stale_core() {
    for state in ["active", "deleting", "deleted"] {
        let (_dir, service, core, project) = fixture();
        let gate = ProjectMaterializationGate::capture(&service, &core, project).unwrap();
        drop(gate.enter(SnapshotMutationKind::CreateDirectory).unwrap());
        fence(&service, project, state);
        assert!(gate.enter(SnapshotMutationKind::WriteChunk).is_err());
        if state != "active" {
            assert!(ProjectMaterializationGate::capture(&service, &core, project).is_err());
        }
    }
    let (_dir, service, core, project) = fixture();
    let gate = ProjectMaterializationGate::capture(&service, &core, project).unwrap();
    service.begin_execution_lifecycle().unwrap();
    assert!(gate.enter(SnapshotMutationKind::CreateFile).is_err());
}

struct DeleteBetweenChunks<'a> {
    original: ProjectMaterializationGate<'a>,
    writes: Cell<usize>,
}
impl SnapshotMutationGate for DeleteBetweenChunks<'_> {
    fn enter(
        &self,
        kind: SnapshotMutationKind,
    ) -> codeswitch_workspace::Result<Box<dyn SnapshotMutationGuard + '_>> {
        if kind == SnapshotMutationKind::WriteChunk {
            self.writes.set(self.writes.get() + 1);
            if self.writes.get() == 2 {
                fence(self.original.coordinator, self.original.project, "deleting");
            }
        }
        self.original.enter(kind)
    }
}
#[test]
fn committed_deletion_stops_actual_copy_at_next_chunk_without_dropping_partial_ownership() {
    let (dir, service, core, project) = fixture();
    let source = dir.path().join("source");
    std::fs::create_dir(&source).unwrap();
    assert!(std::process::Command::new("/usr/bin/git")
        .arg("-C")
        .arg(&source)
        .args(["init", "-q"])
        .env("GIT_CONFIG_NOSYSTEM", "1")
        .env("GIT_CONFIG_GLOBAL", "/dev/null")
        .env_remove("GIT_DIR")
        .env_remove("GIT_WORK_TREE")
        .status()
        .unwrap()
        .success());
    std::fs::write(source.join("large.bin"), vec![91; 4 * 65536]).unwrap();
    let baseline = capture_baseline(&source, SnapshotLimits::default()).unwrap();
    let parent = dir.path().join("copies");
    std::fs::create_dir(&parent).unwrap();
    use std::os::unix::fs::PermissionsExt;
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
    let parent = parent.canonicalize().unwrap();
    let id = Uuid::new_v4();
    let held = File::open(&parent).unwrap();
    let mut owner = RetainedSnapshotMaterializer::from_held_parent(
        &parent,
        held.as_fd(),
        id,
        SnapshotMaterializationPolicy::default(),
    )
    .unwrap();
    let gate = DeleteBetweenChunks {
        original: ProjectMaterializationGate::capture(&service, &core, project).unwrap(),
        writes: Cell::new(0),
    };
    assert!(owner
        .materialize_with_gate(
            baseline.snapshot(),
            &VolumeOperationOptions::default(),
            &gate
        )
        .is_err());
    assert_eq!(gate.writes.get(), 2);
    let partial = parent.join(format!("validation-{id}/large.bin"));
    assert_eq!(std::fs::read(&partial).unwrap(), vec![91; 65536]);
    let retained = owner.retention();
    assert!(
        retained.attempted
            && retained.mutation_attempted
            && retained.root_held
            && retained.partial_file_held
            && !retained.completed
    );
    assert!(owner.observation().is_none());
    assert!(owner
        .materialize(baseline.snapshot(), &VolumeOperationOptions::default())
        .is_err());
    assert_eq!(std::fs::metadata(partial).unwrap().len(), 65536);
}
