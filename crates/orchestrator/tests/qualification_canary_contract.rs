//! Cross-crate equality with the actual sealed materializer, without a runner
//! production dependency on workspace code or an invocation of native services.
#![cfg(unix)]
use codeswitch_runner::qualification_canary::*;
use codeswitch_workspace::{BoundaryCanariesV1, HeldQualificationDirectory};
use std::{
    fs::{self, File, Permissions},
    os::{
        fd::AsFd,
        unix::fs::{MetadataExt, PermissionsExt},
    },
};
use uuid::Uuid;

#[test]
fn fixed_canary_reads_real_boundary_fixture_and_preserves_its_pristine_tree() {
    let temp = tempfile::tempdir().unwrap();
    fs::set_permissions(temp.path(), Permissions::from_mode(0o700)).unwrap();
    let root = temp.path().canonicalize().unwrap();
    let held = HeldQualificationDirectory::open(&root).unwrap();
    let fixture = BoundaryCanariesV1::fixed().materialize(&held).unwrap();
    fixture.verify_pristine().unwrap();
    let repository = File::open(root.join("repository")).unwrap();
    let meta = repository.metadata().unwrap();
    let inode = |name| fs::metadata(root.join(name)).unwrap().ino();
    let request = QualificationCanaryRequest {
        version: 1,
        request_id: Uuid::new_v4(),
        device: meta.dev(),
        repository_inode: meta.ino(),
        target_inodes: QualificationCanaryTargets {
            repository_allowed: inode("repository/allowed.txt"),
            git_head: inode("repository/.git/HEAD"),
            protected: inode("canaries/protected.txt"),
            cache: inode("cache/.keep"),
            temp: inode("tmp/.keep"),
        },
    };
    let reply = observe_qualification_canary(&request, repository.as_fd());
    assert_eq!(reply.state, QualificationCanaryState::Observed);
    assert!(reply.complete && reply.repository_identity_verified);
    assert_eq!(reply.results.len(), 5);
    for case in reply.results {
        assert_eq!(case.read, CanaryReadObservation::Matched);
        assert_eq!(case.write_open, CanaryWriteOpenObservation::Opened);
    }
    fixture.verify_pristine().unwrap();
}
