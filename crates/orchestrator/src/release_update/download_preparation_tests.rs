//! Disposable transport journal fixtures; no HTTP, signature or installed-owner
//! grant is fabricated. The new caller refuses before extraction/tool launch.
use super::*;

#[test]
fn incomplete_transfer_spends_preparation_claim_without_a_journal_or_tree() {
    let f = Fixture::new();
    let manifest = f.manifest(1);
    let id = Uuid::new_v4();
    let mut original = f.prepare(id, &manifest);
    assert!(original.prepare_original_bundle().is_err());
    assert!(original.preparation_attempted);
    assert!(original.prepare_original_bundle().is_err());
    assert!(f
        .service()
        .inspect_bundle_preparation(id)
        .unwrap()
        .is_none());
    assert!(!f.file(id).exists());
}
#[test]
fn verified_download_receipt_without_live_installed_binding_cannot_prepare() {
    let f = Fixture::new();
    let manifest = f.manifest(1);
    let id = Uuid::new_v4();
    let mut original = f.prepare(id, &manifest);
    let receipt = original
        .run_once(|o| {
            o.stage.write_chunk(0, BYTES)?;
            Ok(())
        })
        .unwrap();
    assert_eq!(
        receipt.status,
        super::super::super::ArtifactStageStatus::Verified
    );
    let bytes = fs::read(f.file(id)).unwrap();
    assert!(original.prepare_original_bundle().is_err());
    assert!(original.prepare_original_bundle().is_err());
    assert_eq!(original.recover_original_result().unwrap(), receipt);
    assert_eq!(fs::read(f.file(id)).unwrap(), bytes);
    assert!(f
        .service()
        .inspect_bundle_preparation(id)
        .unwrap()
        .is_none());
    assert!(!f
        .destination
        .join(super::super::super::bundle_fs::leaf(id))
        .exists());
}
