use super::*;
use std::{cell::Cell, os::unix::fs::symlink};

fn parent() -> (tempfile::TempDir, Root) {
    let temporary = tempfile::tempdir().unwrap();
    let path = temporary.path().canonicalize().unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    let root = Root::open(&path).unwrap();
    (temporary, root)
}
fn failed<T>(
    result: std::result::Result<T, ExperimentVolumeRootFailure>,
) -> ExperimentVolumeRootFailure {
    match result {
        Err(e) => e,
        Ok(_) => panic!("expected retained failure"),
    }
}

#[test]
fn original_root_and_marker_are_retained_without_reopening_or_adopting() {
    let (_temp, parent) = parent();
    fs::write(parent.path.join("existing"), b"untouched").unwrap();
    let stop = VolumeCancellation::default();
    let root =
        ExperimentVolumeRoot::create_from_held_parent(&parent.path, &parent.directory, &stop)
            .unwrap();
    let observation = root.verify(&stop).unwrap();
    assert_eq!(
        observation.parent_inode,
        parent.directory.metadata().unwrap().ino()
    );
    assert_ne!(observation.inode, observation.parent_inode);
    assert_eq!(observation.device, observation.parent_device);
    WorkspaceVolume::validate_root(root.path()).unwrap();
    let (cloned, marker) = root.cloned_original_root(&stop).unwrap();
    assert_eq!(
        safe_fs::identity(&cloned.directory.metadata().unwrap()),
        (observation.device, observation.inode)
    );
    assert_eq!(marker.id, observation.marker_id);
    assert!(
        ExperimentVolumeRoot::create_from_held_parent(&parent.path, &parent.directory, &stop)
            .is_err()
    );
    drop(root);
    assert!(parent.path.join(CHILD).join(ROOT_MARKER).is_file());
    assert_eq!(
        fs::read(parent.path.join("existing")).unwrap(),
        b"untouched"
    );
}

#[test]
fn mismatched_or_nonprivate_parent_is_retained_but_never_mutated() {
    let (_temp, parent) = parent();
    let (_other, other) = super::tests::parent();
    let failure = failed(ExperimentVolumeRoot::create_from_held_parent(
        &parent.path,
        &other.directory,
        &VolumeCancellation::default(),
    ));
    assert!(failure.parent_held());
    assert!(!failure.mutation_may_have_started());
    assert!(!parent.path.join(CHILD).exists());
    fs::set_permissions(&parent.path, fs::Permissions::from_mode(0o755)).unwrap();
    let failure = failed(ExperimentVolumeRoot::create_from_held_parent(
        &parent.path,
        &parent.directory,
        &VolumeCancellation::default(),
    ));
    assert!(failure.parent_held());
    assert!(!failure.mutation_may_have_started());
}

#[test]
fn preexisting_child_symlink_directory_or_file_is_never_adopted() {
    for case in 0..3 {
        let (_temp, parent) = parent();
        let (_outside, outside) = super::tests::parent();
        let path = parent.path.join(CHILD);
        match case {
            0 => fs::create_dir(&path).unwrap(),
            1 => fs::write(&path, b"keep").unwrap(),
            _ => symlink(&outside.path, &path).unwrap(),
        }
        let before = safe_fs::identity(&fs::symlink_metadata(&path).unwrap());
        let failure = failed(ExperimentVolumeRoot::create_from_held_parent(
            &parent.path,
            &parent.directory,
            &VolumeCancellation::default(),
        ));
        assert!(failure.parent_held());
        assert!(!failure.root_held());
        assert_eq!(
            before,
            safe_fs::identity(&fs::symlink_metadata(&path).unwrap())
        );
        assert_eq!(fs::read_dir(&outside.path).unwrap().count(), 0);
    }
}

#[test]
fn stop_and_partial_failures_keep_exact_anchors_and_no_cleanup() {
    for stage in [
        "beforeMkdir",
        "afterMkdir",
        "rootHeld",
        "markerHeld",
        "markerWritten",
    ] {
        let (_temp, parent) = parent();
        let stop = VolumeCancellation::default();
        let visited = Cell::new(false);
        let failure = failed(ExperimentVolumeRoot::create_controlled(
            &parent.path,
            &parent.directory,
            &stop,
            |current| {
                if current == stage {
                    visited.set(true);
                    stop.cancel();
                }
                Ok(())
            },
        ));
        assert!(visited.get());
        assert!(matches!(
            failure.error(),
            Error::HelperInterrupted(crate::HelperInterruption::Cancelled)
        ));
        assert!(failure.parent_held());
        assert_eq!(
            failure.root_held(),
            matches!(stage, "rootHeld" | "markerHeld" | "markerWritten")
        );
        drop(failure);
        assert_eq!(parent.path.join(CHILD).exists(), stage != "beforeMkdir");
    }
}

#[test]
fn root_failure_panics_retain_acquired_parent_root_and_marker() {
    let (_temp, parent) = parent();
    let failure = failed(ExperimentVolumeRoot::create_controlled(
        &parent.path,
        &parent.directory,
        &VolumeCancellation::default(),
        |stage| {
            assert_ne!(stage, "markerHeld", "synthetic panic");
            Ok(())
        },
    ));
    assert!(failure.parent_held() && failure.root_held());
    assert!(failure.held.marker_file.is_some());
    assert!(parent.path.join(CHILD).join(ROOT_MARKER).exists());
}

#[test]
fn parent_substitution_cannot_redirect_exclusive_creation() {
    let (temp, parent) = parent();
    let (_outside, outside) = super::tests::parent();
    let original = parent.path.with_extension("moved-original");
    let failure = failed(ExperimentVolumeRoot::create_controlled(
        &parent.path,
        &parent.directory,
        &VolumeCancellation::default(),
        |stage| {
            if stage == "beforeMkdir" {
                fs::rename(&parent.path, &original)?;
                symlink(&outside.path, &parent.path)?;
            }
            Ok(())
        },
    ));
    assert!(failure.parent_held());
    assert!(original.join(CHILD).is_dir());
    assert_eq!(fs::read_dir(&outside.path).unwrap().count(), 0);
    // Restore only test fixture spelling so TempDir cleanup owns its original.
    fs::remove_file(&parent.path).unwrap();
    fs::rename(&original, &parent.path).unwrap();
    drop(temp);
}

#[test]
fn replacement_marker_or_root_cannot_supply_an_original_create_source() {
    for marker_case in [true, false] {
        let (_temp, parent) = parent();
        let stop = VolumeCancellation::default();
        let root =
            ExperimentVolumeRoot::create_from_held_parent(&parent.path, &parent.directory, &stop)
                .unwrap();
        if marker_case {
            let path = root.path().join(ROOT_MARKER);
            let bytes = fs::read(&path).unwrap();
            fs::rename(&path, parent.path.join("original-marker")).unwrap();
            fs::write(&path, bytes).unwrap();
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600)).unwrap();
        } else {
            fs::rename(root.path(), parent.path.join("original-root")).unwrap();
            WorkspaceVolume::initialize_root(root.path()).unwrap();
        }
        assert!(root.verify(&stop).is_err());
        assert!(root.cloned_original_root(&stop).is_err());
        // Rejection occurs before hdiutil; this test performs no native call.
        let outcome = root.create_volume_retained(
            Uuid::new_v4(),
            256,
            &[9; 32],
            &VolumeOperationOptions::default(),
        );
        assert!(
            matches!(outcome,Err(failure) if !failure.retention().native_mutation_may_have_started)
        );
    }
}

#[test]
fn identical_marker_replacement_between_open_and_read_cannot_pass_identity_proof() {
    let (_temp, parent) = parent();
    let root = ExperimentVolumeRoot::create_from_held_parent(
        &parent.path,
        &parent.directory,
        &VolumeCancellation::default(),
    )
    .unwrap();
    let bytes = serde_json::to_vec(&root.marker).unwrap();
    let path = root.path().join(ROOT_MARKER);
    assert!(
        verify_marker_controlled(&root.root, &root.marker_file, &bytes, || {
            fs::rename(&path, parent.path.join("original-marker"))?;
            fs::write(&path, &bytes)?;
            fs::set_permissions(&path, fs::Permissions::from_mode(0o600))?;
            Ok(())
        })
        .is_err()
    );
    assert!(root.verify(&VolumeCancellation::default()).is_err());
}
