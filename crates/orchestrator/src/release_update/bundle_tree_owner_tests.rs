use super::*;
use crate::release_update::bundle_fs::creation::{with_hook, Boundary};
use std::os::unix::fs::MetadataExt;

#[test]
fn actual_preparation_failure_after_open_retains_fd_and_only_recovers_original_receipt() {
    for unwind in [false, true] {
        let f = Fixture::new();
        let bytes = archive(|_| {});
        let mut stage = f.stage(&bytes);
        let mut owner = stage
            .prepare_bundle(&f.session, f.helper.clone(), trust())
            .unwrap();
        let request = owner.request_id();
        let staged = f.path.join(super::super::super::staging_fs::leaf(request));
        let before = fs::read(&staged).unwrap();
        let receipt = with_hook(
            move |boundary, _| {
                if boundary == Boundary::Opened {
                    assert!(!unwind, "fixture unwind with original prepared-tree FD");
                    return Err(refusal("fixture original tree post-open refusal"));
                }
                Ok(())
            },
            || owner.run(),
        )
        .unwrap();
        assert_eq!(receipt.request_id, request);
        assert_eq!(receipt.status, BundlePreparationStatus::RecoveryRequired);
        assert_eq!(
            receipt.failure,
            Some(BundlePreparationFailure::ValidationOrEffectUncertain)
        );
        assert_eq!(receipt.completed_checks, 0);
        assert!(receipt.tree.is_none() && !receipt.execution_available);
        assert!(owner.started && owner.reserved && owner.tree.is_none() && owner.command.is_none());
        let partial_path = f.path.join(super::super::super::bundle_fs::leaf(request));
        let metadata = fs::metadata(&partial_path).unwrap();
        let original_identity = (metadata.dev(), metadata.ino());
        assert_eq!(
            owner.tree_creation.as_ref().unwrap().held_identity(),
            Some(original_identity)
        );
        assert_eq!(fs::read_dir(&partial_path).unwrap().count(), 0);
        assert_eq!(owner.recover_original_result().unwrap(), receipt);
        assert_eq!(
            f.service().inspect_bundle_preparation(request).unwrap(),
            Some(receipt.clone())
        );
        assert!(owner.run().is_err());
        assert_eq!(owner.recover_original_result().unwrap(), receipt);
        assert_eq!(
            owner.tree_creation.as_ref().unwrap().held_identity(),
            Some(original_identity)
        );
        assert_eq!(fs::read(&staged).unwrap(), before);
        assert_eq!(fs::read_dir(&partial_path).unwrap().count(), 0);
    }
}
