//! Fault/effect-boundary simulations. No hdiutil/diskutil/APFS is invoked.
use super::*;
use std::cell::RefCell;

#[derive(Default)]
struct Faults {
    synthetic: bool,
    fail: Option<VolumeFailureStage>,
    panic: Option<VolumeFailureStage>,
    publication_fail: bool,
    mutation_calls: usize,
    attached: bool,
    conflicting_manifest: Option<PathBuf>,
}
thread_local! { static FAULT:RefCell<Faults> = RefCell::new(Faults::default()); }
struct TestScope;
impl TestScope {
    fn new() -> Self {
        FAULT.with(|s| {
            *s.borrow_mut() = Faults {
                synthetic: true,
                ..Default::default()
            }
        });
        Self
    }
}
impl Drop for TestScope {
    fn drop(&mut self) {
        FAULT.with(|s| *s.borrow_mut() = Faults::default());
    }
}
pub(super) fn synthetic() -> bool {
    FAULT.with(|s| s.borrow().synthetic)
}
pub(super) fn boundary(stage: VolumeFailureStage) -> Result<()> {
    FAULT.with(|s| {
        let s = s.borrow();
        if stage == VolumeFailureStage::InitialManifest {
            if let Some(path) = &s.conflicting_manifest {
                fs::write(path, b"existing manifest must not be replaced")?;
            }
        }
        assert_ne!(s.panic, Some(stage), "synthetic volume boundary panic");
        if s.fail == Some(stage) {
            Err(Error::Unsupported(
                "synthetic primary boundary failure".into(),
            ))
        } else {
            Ok(())
        }
    })
}
pub(super) fn uncertain() -> Result<()> {
    if FAULT.with(|s| s.borrow().publication_fail) {
        Err(Error::Unsupported("synthetic publication failure".into()))
    } else {
        Ok(())
    }
}
pub(super) fn mutation_command(volume: &WorkspaceVolume) -> Option<Result<()>> {
    if !synthetic() {
        return None;
    }
    FAULT.with(|s| s.borrow_mut().mutation_calls += 1);
    let result = match volume.manifest.pending.as_ref().unwrap().operation {
        VolumeMutation::Create => fs::write(
            volume.image_path(),
            b"synthetic ordinary file; never an APFS image",
        )
        .map_err(Error::Io),
        VolumeMutation::Attach => {
            FAULT.with(|s| s.borrow_mut().attached = true);
            Ok(())
        }
        VolumeMutation::Detach => panic!("retained tests must not detach"),
    };
    Some(result)
}
pub(super) fn inspect(volume: &WorkspaceVolume) -> Option<Result<Option<MountIdentity>>> {
    if !synthetic() {
        return None;
    }
    Some(Ok(if FAULT.with(|s| s.borrow().attached) {
        // Synthetic post-command boundary only, never native qualification.
        Some(MountIdentity {
            device: "/dev/disk-synthetic".into(),
            mountpoint: volume.mount_path(),
            volume_uuid: "4d3d7cac-cb53-4e03-8b8a-b87f334afef0".into(),
        })
    } else {
        None
    }))
}
fn root() -> (tempfile::TempDir, PathBuf) {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().canonicalize().unwrap().join("private-root");
    WorkspaceVolume::initialize_root(&path).unwrap();
    (dir, path)
}
fn options() -> VolumeOperationOptions {
    VolumeOperationOptions::default()
}
fn create(path: &Path, id: Uuid) -> std::result::Result<WorkspaceVolume, RetainedVolumeFailure> {
    WorkspaceVolume::create_retained_with_options(path, id, 256, &[151; 32], &options())
}
fn failed<T>(outcome: std::result::Result<T, RetainedVolumeFailure>) -> RetainedVolumeFailure {
    match outcome {
        Err(f) => f,
        Ok(_) => panic!("failure expected"),
    }
}
fn mutation_calls() -> usize {
    FAULT.with(|s| s.borrow().mutation_calls)
}
fn hold_identity(root: &Root) -> (u64, u64) {
    safe_fs::identity(&root.directory.metadata().unwrap())
}

#[test]
fn preflight_rejection_has_no_mutation_and_creates_nothing() {
    let _scope = TestScope::new();
    let (_dir, path) = root();
    let id = Uuid::new_v4();
    let failure = failed(WorkspaceVolume::create_retained_with_options(
        &path,
        id,
        1,
        &[151; 32],
        &options(),
    ));
    assert_eq!(failure.stage(), VolumeFailureStage::Preflight);
    assert!(!failure.retention().mutation_may_have_started);
    assert!(!failure.retention().parent_held);
    assert!(!path.join(id.to_string()).exists());
    assert_eq!(mutation_calls(), 0);
}

#[test]
fn earliest_parent_and_container_handles_survive_each_pre_helper_boundary() {
    for (stage, container, lease_file, exclusive) in [
        (VolumeFailureStage::ContainerCreate, false, false, false),
        (VolumeFailureStage::ContainerOpen, false, false, false),
        (VolumeFailureStage::ContainerPermissions, true, false, false),
        (VolumeFailureStage::LeaseOpen, true, false, false),
        (VolumeFailureStage::LeaseAcquire, true, true, false),
        (VolumeFailureStage::InitialManifest, true, true, true),
    ] {
        let _scope = TestScope::new();
        let (_dir, path) = root();
        let expected = safe_fs::identity(&fs::metadata(&path).unwrap());
        let id = Uuid::new_v4();
        FAULT.with(|s| s.borrow_mut().fail = Some(stage));
        let failure = failed(create(&path, id));
        assert_eq!(failure.stage(), stage);
        let state = failure.retention();
        assert!(state.parent_held && state.mutation_may_have_started);
        assert!(!state.native_mutation_may_have_started);
        assert_eq!(
            (
                state.container_held,
                state.lease_file_held,
                state.exclusive_lease_held
            ),
            (container, lease_file, exclusive)
        );
        let root = failure
            .retained
            .root
            .as_ref()
            .or_else(|| failure.retained.volume.as_ref().map(|v| &v.root))
            .unwrap();
        assert_eq!(hold_identity(root), expected);
        assert_eq!(mutation_calls(), 0);
        if exclusive {
            assert!(open_lease(&path.join(id.to_string())).is_err());
        }
        drop(failure);
        if stage != VolumeFailureStage::ContainerCreate {
            assert!(path.join(id.to_string()).exists());
        }
    }
}

#[test]
fn exclusive_directory_error_retains_parent_without_adopting_existing_container() {
    let _scope = TestScope::new();
    let (_dir, path) = root();
    let id = Uuid::new_v4();
    let existing = path.join(id.to_string());
    fs::create_dir(&existing).unwrap();
    fs::write(existing.join("keep"), b"untouched").unwrap();
    let failure = failed(create(&path, id));
    assert_eq!(failure.stage(), VolumeFailureStage::ContainerCreate);
    assert!(failure.retention().parent_held);
    assert!(!failure.retention().container_held);
    drop(failure);
    assert_eq!(fs::read(existing.join("keep")).unwrap(), b"untouched");
    assert_eq!(mutation_calls(), 0);
}

#[test]
fn exclusive_manifest_error_retains_full_original_lease_without_overwrite() {
    let _scope = TestScope::new();
    let (_dir, path) = root();
    let id = Uuid::new_v4();
    let manifest = path.join(id.to_string()).join(MANIFEST);
    FAULT.with(|s| s.borrow_mut().conflicting_manifest = Some(manifest.clone()));
    let failure = failed(create(&path, id));
    assert_eq!(failure.stage(), VolumeFailureStage::InitialManifest);
    assert!(failure.retention().exclusive_lease_held);
    assert!(!failure.retention().native_mutation_may_have_started);
    assert_eq!(mutation_calls(), 0);
    assert!(failure.publication_error().is_none());
    assert!(open_lease(&path.join(id.to_string())).is_err());
    drop(failure);
    assert_eq!(
        fs::read(manifest).unwrap(),
        b"existing manifest must not be replaced"
    );
}

#[test]
fn post_create_failure_retains_original_lease_operation_and_image_after_drop() {
    for stage in [
        VolumeFailureStage::CreateImage,
        VolumeFailureStage::CreatedImageMetadata,
        VolumeFailureStage::VerifyCreatedImage,
        VolumeFailureStage::SettleCreated,
    ] {
        let _scope = TestScope::new();
        let (_dir, path) = root();
        let id = Uuid::new_v4();
        FAULT.with(|s| s.borrow_mut().fail = Some(stage));
        let failure = failed(create(&path, id));
        let retained = failure.retention();
        assert!(
            retained.parent_held
                && retained.container_held
                && retained.exclusive_lease_held
                && retained.native_mutation_may_have_started
        );
        let status = failure.attempted_status().unwrap();
        assert_eq!(status.id, id);
        assert_eq!(status.pending_operation, Some(VolumeMutation::Create));
        assert!(status.operation_id.is_some());
        assert!(open_lease(&path.join(id.to_string())).is_err());
        let manifest_before = fs::read(path.join(id.to_string()).join(MANIFEST)).unwrap();
        drop(failure);
        assert_eq!(
            fs::read(path.join(id.to_string()).join(MANIFEST)).unwrap(),
            manifest_before
        );
        assert!(open_lease(&path.join(id.to_string())).is_ok());
        assert_eq!(
            path.join(id.to_string()).join(IMAGE).exists(),
            stage != VolumeFailureStage::CreateImage
        );
    }
}

#[test]
fn primary_and_failed_uncertainty_publication_are_both_retained() {
    let _scope = TestScope::new();
    let (_dir, path) = root();
    let id = Uuid::new_v4();
    FAULT.with(|s| {
        let mut s = s.borrow_mut();
        s.fail = Some(VolumeFailureStage::VerifyCreatedImage);
        s.publication_fail = true;
    });
    let failure = failed(create(&path, id));
    assert!(failure.error().to_string().contains("primary boundary"));
    assert!(failure
        .publication_error()
        .unwrap()
        .to_string()
        .contains("publication failure"));
    assert!(failure.retention().exclusive_lease_held);
    assert!(failure.attempted_status().unwrap().operation_id.is_some());
}

#[test]
fn consumed_attach_owner_survives_preflight_and_all_post_effect_failures() {
    for stage in [
        VolumeFailureStage::AttachPreflight,
        VolumeFailureStage::MountpointPreparation,
        VolumeFailureStage::AttachIntent,
        VolumeFailureStage::AttachImage,
        VolumeFailureStage::VerifyAttachedImage,
        VolumeFailureStage::MountedMetadata,
        VolumeFailureStage::SettleMounted,
    ] {
        let _scope = TestScope::new();
        let (_dir, path) = root();
        let id = Uuid::new_v4();
        let volume = create(&path, id).unwrap();
        let root_id = hold_identity(&volume.root);
        let container_id = hold_identity(&volume.container);
        FAULT.with(|s| {
            let mut s = s.borrow_mut();
            s.mutation_calls = 0;
            s.fail = Some(stage);
        });
        let failure = failed(volume.attach_retained_with_options(&[151; 32], &options()));
        assert_eq!(failure.stage(), stage);
        assert!(failure.retention().exclusive_lease_held);
        let original = failure.retained.volume.as_ref().unwrap();
        assert_eq!(hold_identity(&original.root), root_id);
        assert_eq!(hold_identity(&original.container), container_id);
        assert!(open_lease(&path.join(id.to_string())).is_err());
        let expected_native = matches!(
            stage,
            VolumeFailureStage::AttachImage
                | VolumeFailureStage::VerifyAttachedImage
                | VolumeFailureStage::MountedMetadata
                | VolumeFailureStage::SettleMounted
        );
        assert_eq!(
            failure.retention().native_mutation_may_have_started,
            expected_native
        );
        if expected_native {
            assert_eq!(
                failure.attempted_status().unwrap().pending_operation,
                Some(VolumeMutation::Attach)
            );
        }
        drop(failure);
        assert!(path.join(id.to_string()).join(IMAGE).exists());
        assert!(open_lease(&path.join(id.to_string())).is_ok());
    }
}

#[test]
fn cancelled_attach_retains_original_volume_without_native_mutation() {
    let _scope = TestScope::new();
    let (_dir, path) = root();
    let id = Uuid::new_v4();
    let volume = create(&path, id).unwrap();
    let options = options();
    options.cancellation.cancel();
    let failure = failed(volume.attach_retained_with_options(&[151; 32], &options));
    assert!(failure.retention().exclusive_lease_held);
    assert!(!failure.retention().native_mutation_may_have_started);
    assert!(open_lease(&path.join(id.to_string())).is_err());
}

#[test]
fn panic_at_post_effect_boundary_cannot_drop_original_handles() {
    let _scope = TestScope::new();
    let (_dir, path) = root();
    let id = Uuid::new_v4();
    FAULT.with(|s| s.borrow_mut().panic = Some(VolumeFailureStage::VerifyCreatedImage));
    let failure = failed(create(&path, id));
    assert!(failure.error().to_string().contains("interrupted"));
    assert!(failure.retention().exclusive_lease_held);
    assert!(open_lease(&path.join(id.to_string())).is_err());
}

#[test]
fn compatibility_wrapper_releases_only_descriptors_and_keeps_error_precedence() {
    let _scope = TestScope::new();
    let (_dir, path) = root();
    let id = Uuid::new_v4();
    FAULT.with(|s| {
        let mut s = s.borrow_mut();
        s.fail = Some(VolumeFailureStage::VerifyCreatedImage);
        s.publication_fail = true;
    });
    let error = match WorkspaceVolume::create_with_options(&path, id, 256, &[151; 32], &options()) {
        Err(e) => e,
        Ok(_) => panic!("expected compatibility error"),
    };
    assert!(error.to_string().contains("publication failure"));
    assert!(path.join(id.to_string()).join(IMAGE).exists());
    assert!(open_lease(&path.join(id.to_string())).is_ok());
}

#[test]
fn replacing_parent_path_does_not_replace_retained_parent_descriptor() {
    let _scope = TestScope::new();
    let (dir, path) = root();
    let id = Uuid::new_v4();
    FAULT.with(|s| s.borrow_mut().fail = Some(VolumeFailureStage::ContainerOpen));
    let failure = failed(create(&path, id));
    let original = hold_identity(failure.retained.root.as_ref().unwrap());
    let moved = dir.path().join("moved-original");
    fs::rename(&path, &moved).unwrap();
    fs::create_dir(&path).unwrap();
    assert_eq!(
        hold_identity(failure.retained.root.as_ref().unwrap()),
        original
    );
    assert!(failure.retained.root.as_ref().unwrap().verify().is_err());
    drop(failure);
    assert!(moved.join(id.to_string()).exists());
    assert!(path.read_dir().unwrap().next().is_none());
}

#[test]
fn existing_mount_publication_failure_keeps_owner_without_claiming_new_attach() {
    let _scope = TestScope::new();
    let (_dir, path) = root();
    let id = Uuid::new_v4();
    let volume = create(&path, id).unwrap();
    FAULT.with(|s| {
        let mut s = s.borrow_mut();
        s.attached = true;
        s.mutation_calls = 0;
        s.fail = Some(VolumeFailureStage::ExistingMountPublication);
    });
    let failure = failed(volume.attach_retained_with_options(&[151; 32], &options()));
    assert_eq!(
        failure.stage(),
        VolumeFailureStage::ExistingMountPublication
    );
    assert!(failure.retention().exclusive_lease_held);
    assert!(failure.retention().mutation_may_have_started);
    assert!(!failure.retention().native_mutation_may_have_started);
    assert_eq!(mutation_calls(), 0);
    assert!(failure.publication_error().is_none());
    assert!(open_lease(&path.join(id.to_string())).is_err());
}

#[test]
fn post_attach_panic_preserves_original_operation_and_lease() {
    let _scope = TestScope::new();
    let (_dir, path) = root();
    let id = Uuid::new_v4();
    let volume = create(&path, id).unwrap();
    FAULT.with(|s| s.borrow_mut().panic = Some(VolumeFailureStage::VerifyAttachedImage));
    let failure = failed(volume.attach_retained_with_options(&[151; 32], &options()));
    assert!(failure.error().to_string().contains("interrupted"));
    assert!(failure.retention().exclusive_lease_held);
    assert!(failure.retention().native_mutation_may_have_started);
    let status = failure.attempted_status().unwrap();
    assert_eq!(status.pending_operation, Some(VolumeMutation::Attach));
    assert!(status.operation_id.is_some());
    assert!(open_lease(&path.join(id.to_string())).is_err());
}
