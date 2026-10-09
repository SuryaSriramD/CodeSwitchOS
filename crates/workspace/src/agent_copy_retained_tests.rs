use super::*;
use crate::{SnapshotMutationGuard, SnapshotMutationKind};
use std::{cell::Cell, os::unix::fs::PermissionsExt};
struct Guard;
impl SnapshotMutationGuard for Guard {}
struct Gate {
    writes: Cell<usize>,
    refuse_at: usize,
}
impl SnapshotMutationGate for Gate {
    fn enter(&self, kind: SnapshotMutationKind) -> Result<Box<dyn SnapshotMutationGuard + '_>> {
        if kind == SnapshotMutationKind::WriteChunk {
            self.writes.set(self.writes.get() + 1);
            if self.writes.get() == self.refuse_at {
                return Err(Error::ReconciliationRequired);
            }
        }
        Ok(Box::new(Guard))
    }
}
fn fixture() -> (tempfile::TempDir, PathBuf, AgentBaseline) {
    let dir = tempfile::tempdir().unwrap();
    let parent = dir.path().canonicalize().unwrap();
    std::fs::set_permissions(&parent, std::fs::Permissions::from_mode(0o700)).unwrap();
    let source = parent.join("source");
    std::fs::create_dir(&source).unwrap();
    git2::Repository::init(&source).unwrap();
    std::fs::write(source.join("large.bin"), vec![47; 4 * 65536]).unwrap();
    let baseline = capture_baseline(&source, SnapshotLimits::default()).unwrap();
    (dir, parent, baseline)
}
fn owner(parent: &Path) -> RetainedAgentCopy {
    RetainedAgentCopy::from_held_parent(parent, File::open(parent).unwrap().as_fd(), Uuid::new_v4())
        .unwrap()
}
#[test]
fn bounded_agent_copy_returns_original_descriptor_once_and_keeps_original_source() {
    let (_temp, parent, baseline) = fixture();
    let mut owner = owner(&parent);
    let options = VolumeOperationOptions::default();
    owner
        .materialize(
            &baseline,
            &options,
            &Gate {
                writes: Cell::new(0),
                refuse_at: usize::MAX,
            },
        )
        .unwrap();
    let fresh = owner.take_prepared(&baseline, &options).unwrap();
    assert_eq!(fresh.repository().root, owner.destination());
    assert!(owner.take_prepared(&baseline, &options).is_err());
    assert_eq!(
        std::fs::read(owner.destination().join("large.bin")).unwrap(),
        vec![47; 4 * 65536]
    );
    baseline.verify_source().unwrap();
}
#[test]
fn refusal_keeps_actual_partial_file_and_cannot_return_or_retry() {
    let (_temp, parent, baseline) = fixture();
    let mut owner = owner(&parent);
    let options = VolumeOperationOptions::default();
    let gate = Gate {
        writes: Cell::new(0),
        refuse_at: 2,
    };
    assert!(owner.materialize(&baseline, &options, &gate).is_err());
    assert_eq!(
        std::fs::read(owner.destination().join("large.bin")).unwrap(),
        vec![47; 65536]
    );
    assert!(owner.retention().partial_file_held && !owner.retention().completed);
    assert!(owner.take_prepared(&baseline, &options).is_err());
    assert!(owner.materialize(&baseline, &options, &gate).is_err());
    assert_eq!(gate.writes.get(), 2);
}
#[test]
fn wrong_snapshot_consumes_fresh_result_without_reissuing_original() {
    let (_temp, parent, baseline) = fixture();
    let mut owner = owner(&parent);
    let options = VolumeOperationOptions::default();
    owner
        .materialize(
            &baseline,
            &options,
            &Gate {
                writes: Cell::new(0),
                refuse_at: usize::MAX,
            },
        )
        .unwrap();
    std::fs::write(baseline.snapshot().source_root().join("new.txt"), b"later").unwrap();
    let changed =
        capture_baseline(baseline.snapshot().source_root(), SnapshotLimits::default()).unwrap();
    assert!(owner.take_prepared(&changed, &options).is_err());
    assert!(owner.take_prepared(&baseline, &options).is_err());
    assert!(owner.retention().completed && owner.retention().root_held);
}
#[test]
fn held_parent_substitution_refuses_before_child_effects() {
    let (_temp, parent, baseline) = fixture();
    let target = parent.join("copies");
    std::fs::create_dir(&target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
    let mut owner = owner(&target);
    std::fs::rename(&target, parent.join("retained")).unwrap();
    std::fs::create_dir(&target).unwrap();
    std::fs::set_permissions(&target, std::fs::Permissions::from_mode(0o700)).unwrap();
    assert!(owner
        .materialize(
            &baseline,
            &VolumeOperationOptions::default(),
            &Gate {
                writes: Cell::new(0),
                refuse_at: usize::MAX
            }
        )
        .is_err());
    assert!(!owner.destination().exists());
    assert!(owner.retention().attempted && !owner.retention().root_held);
}
