use super::*;
use std::{
    fs::File,
    os::fd::{AsFd, AsRawFd},
    os::unix::fs::PermissionsExt,
};
struct Fixture {
    _temp: tempfile::TempDir,
    parent: std::path::PathBuf,
    snapshot: Snapshot,
    id: Uuid,
}
impl Fixture {
    fn new() -> Self {
        let temp = tempfile::tempdir().unwrap();
        let parent = temp.path().canonicalize().unwrap();
        std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
        let source = parent.join("source");
        std::fs::create_dir(&source).unwrap();
        git2::Repository::init(&source).unwrap();
        std::fs::write(source.join("script"), b"#!/bin/sh\nexit 0\n").unwrap();
        std::fs::set_permissions(
            source.join("script"),
            std::fs::Permissions::from_mode(0o700),
        )
        .unwrap();
        let snapshot = crate::capture(
            &source,
            &["script".into()],
            crate::SnapshotLimits::default(),
        )
        .unwrap();
        Self {
            _temp: temp,
            parent,
            snapshot,
            id: Uuid::new_v4(),
        }
    }
    fn owner(&self) -> RetainedDependencySnapshotMaterializer {
        RetainedDependencySnapshotMaterializer::from_held_parent(
            &self.parent,
            File::open(&self.parent).unwrap().as_fd(),
            self.id,
            SnapshotMaterializationPolicy::default(),
        )
        .unwrap()
    }
}
#[test]
fn completed_dependent_materializer_lends_only_original_verified_root() {
    let f = Fixture::new();
    let mut owner = f.owner();
    let options = VolumeOperationOptions::default();
    assert!(owner.verified_directory_fd(&f.snapshot, &options).is_err());
    let observation = owner.materialize(&f.snapshot, &options).unwrap().clone();
    assert_eq!(
        observation.repository.root,
        f.parent.join(format!("worker-input-{}", f.id))
    );
    assert_eq!(observation.snapshot_id, f.snapshot.id());
    assert!(!observation.execution_available);
    let fd = owner.verified_directory_fd(&f.snapshot, &options).unwrap();
    assert!(fd.as_raw_fd() >= 0);
    let repo = git2::Repository::open(&observation.repository.root).unwrap();
    assert!(repo.statuses(None).unwrap().is_empty());
    assert_eq!(
        repo.index()
            .unwrap()
            .get_path(std::path::Path::new("script"), 0)
            .unwrap()
            .mode,
        0o100755
    );
    assert!(owner.materialize(&f.snapshot, &options).is_err());
}
#[test]
fn failed_or_stopped_dependent_materializer_never_lends_prepared_fd() {
    let f = Fixture::new();
    let mut owner = f.owner();
    let options = VolumeOperationOptions::default();
    options.cancellation.cancel();
    assert!(owner.materialize(&f.snapshot, &options).is_err());
    assert!(owner
        .verified_directory_fd(&f.snapshot, &VolumeOperationOptions::default())
        .is_err());
    assert!(owner.retention().attempted);
    assert!(!owner.retention().completed);
}
#[test]
fn dependent_root_substitution_cannot_recreate_descriptor_access() {
    let f = Fixture::new();
    let mut owner = f.owner();
    let options = VolumeOperationOptions::default();
    let observed = owner.materialize(&f.snapshot, &options).unwrap().clone();
    let moved = f.parent.join("original-retained");
    std::fs::rename(&observed.repository.root, &moved).unwrap();
    std::fs::create_dir(&observed.repository.root).unwrap();
    std::fs::set_permissions(
        &observed.repository.root,
        std::fs::Permissions::from_mode(0o700),
    )
    .unwrap();
    assert!(owner.verified_directory_fd(&f.snapshot, &options).is_err());
    drop(owner);
    assert!(moved.join("script").exists());
}
#[test]
fn completed_dependency_drop_keeps_independent_repository_and_no_cleanup() {
    let f = Fixture::new();
    let path = {
        let mut owner = f.owner();
        owner
            .materialize(&f.snapshot, &VolumeOperationOptions::default())
            .unwrap()
            .repository
            .root
            .clone()
    };
    assert!(path.join("script").exists());
    assert!(git2::Repository::open(path).is_ok());
}
