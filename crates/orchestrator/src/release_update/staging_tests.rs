use super::*;
use codeswitch_storage::Store;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    os::unix::fs::{symlink, PermissionsExt},
    path::PathBuf,
};
use uuid::Uuid;

const BYTES: &[u8] = b"synthetic bounded artifact";
#[test]
fn verified_stage_uses_the_exact_held_guard_and_lost_ack_never_replays() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut stage = f.prepare(id, &manifest);
    stage.reserve().unwrap();
    stage.write_chunk(0, BYTES).unwrap();
    staging::FAULT.set(2);
    assert!(stage.finish().is_err());
    let receipt = f.service().inspect_artifact_stage(id).unwrap().unwrap();
    let guard = f.store.dispatch_guard().unwrap();
    stage.revalidate_with_dispatch(&guard).unwrap();
    stage.revalidate_with_dispatch(&guard).unwrap();
    assert_eq!(fs::read(f.file(id)).unwrap(), BYTES);
    drop(guard);
    assert_eq!(stage.finish().unwrap(), receipt);
    let foreign = Fixture::new();
    let guard = foreign.store.dispatch_guard().unwrap();
    assert!(stage.revalidate_with_dispatch(&guard).is_err());
}
#[test]
fn guarded_stage_readback_rejects_changed_bytes_and_sticky_stop() {
    for stop in [false, true] {
        let f = Fixture::new();
        let manifest = f.manifest(1, BYTES);
        let id = Uuid::new_v4();
        let mut stage = f.prepare(id, &manifest);
        stage.reserve().unwrap();
        stage.write_chunk(0, BYTES).unwrap();
        stage.finish().unwrap();
        if stop {
            stage.stop_handle().cancel();
        } else {
            fs::write(f.file(id), vec![b'x'; BYTES.len()]).unwrap();
        }
        let guard = f.store.dispatch_guard().unwrap();
        assert!(stage.revalidate_with_dispatch(&guard).is_err());
    }
}
#[test]
fn guarded_stage_revalidation_refuses_a_new_manifest_without_overwriting_history() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut stage = f.prepare(id, &manifest);
    stage.reserve().unwrap();
    stage.write_chunk(0, BYTES).unwrap();
    let receipt = stage.finish().unwrap();
    f.manifest(2, BYTES);
    let guard = f.store.dispatch_guard().unwrap();
    assert!(stage.revalidate_with_dispatch(&guard).is_err());
    drop(guard);
    assert_eq!(
        f.service().inspect_artifact_stage(id).unwrap(),
        Some(receipt)
    );
}
#[test]
fn guarded_stage_matching_bytes_cannot_replace_a_missing_original_receipt() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut stage = f.prepare(id, &manifest);
    stage.reserve().unwrap();
    stage.write_chunk(0, BYTES).unwrap();
    stage.finish().unwrap();
    let db = rusqlite::Connection::open(f.directory.path().join("staging.db")).unwrap();
    db.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    db.pragma_update(None, "foreign_keys", "OFF").unwrap();
    db.execute(
        "DELETE FROM commands WHERE command_id=?1",
        [format!("release-staging:{id}:intent")],
    )
    .unwrap();
    let guard = f.store.dispatch_guard().unwrap();
    assert!(stage.revalidate_with_dispatch(&guard).is_err());
    assert_eq!(fs::read(f.file(id)).unwrap(), BYTES);
}
struct Fixture {
    directory: tempfile::TempDir,
    destination: PathBuf,
    store: Store,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let destination = directory.path().canonicalize().unwrap().join("staging");
        fs::create_dir(&destination).unwrap();
        fs::set_permissions(&destination, fs::Permissions::from_mode(0o700)).unwrap();
        let store = Store::open(directory.path().join("staging.db"), &[71; 32]).unwrap();
        Self {
            directory,
            destination,
            store,
        }
    }
    fn service(&self) -> ReleaseUpdateService<'_> {
        ReleaseUpdateService::with_native_trust(&self.store, tests::installation(), tests::trust())
    }
    fn destination(&self) -> ArtifactStagingDirectory {
        ArtifactStagingDirectory::from_private_directory(
            &self.destination,
            File::open(&self.destination).unwrap(),
        )
        .unwrap()
    }
    fn manifest(&self, generation: u64, bytes: &[u8]) -> ReleaseReceipt {
        let mut payload = tests::payload(generation);
        payload.issued_at_ms = super::now() - 1000;
        payload.expires_at_ms = super::now() + 3_600_000;
        payload.artifact.size_bytes = bytes.len() as u64;
        payload.artifact.sha256 = format!("{:x}", Sha256::digest(bytes));
        self.service()
            .accept_manifest(Uuid::new_v4(), &tests::sign(payload))
            .unwrap()
    }
    fn prepare(&self, id: Uuid, manifest: &ReleaseReceipt) -> ArtifactStage<'_> {
        self.service()
            .prepare_artifact_stage(
                id,
                manifest,
                self.destination(),
                RollbackReferences::default(),
            )
            .unwrap()
    }
    fn file(&self, id: Uuid) -> PathBuf {
        self.destination.join(staging_fs::leaf(id))
    }
}

#[test]
fn lost_intent_and_terminal_ack_keep_original_owner_and_exact_receipts() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    staging::FAULT.set(1);
    assert!(owner.reserve().is_err());
    assert!(
        !f.file(id).exists(),
        "intent persistence precedes file effects"
    );
    assert_eq!(
        owner.reserve().unwrap().status,
        ArtifactStageStatus::Claimed
    );
    let chunk = owner.write_chunk(0, BYTES).unwrap();
    assert_eq!(owner.write_chunk(0, BYTES).unwrap(), chunk);
    assert_eq!(fs::read(f.file(id)).unwrap(), BYTES);
    staging::FAULT.set(2);
    assert!(owner.finish().is_err());
    let saved = f.service().inspect_artifact_stage(id).unwrap().unwrap();
    assert_eq!(saved.status, ArtifactStageStatus::Verified);
    let mut next = f.prepare(Uuid::new_v4(), &manifest);
    next.reserve().unwrap();
    next.write_chunk(0, BYTES).unwrap();
    next.finish().unwrap();
    assert_eq!(
        owner.finish().unwrap(),
        saved,
        "late ACK must not overwrite newer head"
    );
    assert!(!saved.execution_available);
    assert_eq!(
        saved.expected_artifact_sha256,
        format!("{:x}", Sha256::digest(BYTES))
    );
    assert_eq!(saved.expected_artifact_bytes, BYTES.len() as u64);
}

#[test]
fn restart_and_matching_file_never_recreate_original_staging_owner() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    owner.reserve().unwrap();
    owner.write_chunk(0, BYTES).unwrap();
    drop(owner);
    let reopened = Store::open(f.directory.path().join("staging.db"), &[71; 32]).unwrap();
    let service =
        ReleaseUpdateService::with_native_trust(&reopened, tests::installation(), tests::trust());
    assert_eq!(
        service.inspect_artifact_stage(id).unwrap().unwrap().status,
        ArtifactStageStatus::Claimed
    );
    let detail = service.inspect_artifact_stage_details(id).unwrap().unwrap();
    assert_eq!(detail.manifest, manifest);
    assert_eq!(detail.staged_path, f.file(id));
    assert!(detail.recovery_required);
    assert!(!detail.execution_available);
    assert!(service
        .prepare_artifact_stage(
            id,
            &manifest,
            f.destination(),
            RollbackReferences::default()
        )
        .is_err());
    assert!(service
        .prepare_artifact_stage(
            Uuid::new_v4(),
            &manifest,
            f.destination(),
            RollbackReferences::default()
        )
        .is_err());
    assert_eq!(fs::read(f.file(id)).unwrap(), BYTES);
}

#[test]
fn chunk_bounds_are_checked_before_effect_and_bad_digest_cannot_verify() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    owner.reserve().unwrap();
    assert!(owner.write_chunk(0, &[]).is_err());
    assert!(owner.write_chunk(0, &vec![0; 65537]).is_err());
    assert!(owner.write_chunk(1, BYTES).is_err());
    assert!(owner.write_chunk(0, &vec![0; BYTES.len() + 1]).is_err());
    assert!(!f.file(id).exists());
    let bad = vec![b'!'; BYTES.len()];
    owner.write_chunk(0, &bad[..3]).unwrap();
    assert!(
        owner.finish().is_err(),
        "incomplete finish is not a verified artifact"
    );
    owner.write_chunk(3, &bad[3..]).unwrap();
    let receipt = owner.finish().unwrap();
    assert_eq!(receipt.status, ArtifactStageStatus::Rejected);
    assert!(!receipt.execution_available);
    assert_eq!(fs::read(f.file(id)).unwrap(), bad);
}

#[test]
fn partial_disk_failure_retains_original_unknown_file_without_retry() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    owner.reserve().unwrap();
    staging_fs::FAULT.set(1);
    assert!(owner.write_chunk(0, BYTES).is_err());
    assert_eq!(fs::read(f.file(id)).unwrap(), &BYTES[..1]);
    assert!(owner.write_chunk(0, BYTES).is_err());
    let receipt = owner.finish().unwrap();
    assert_eq!(receipt.status, ArtifactStageStatus::RecoveryRequired);
    assert_eq!(receipt.bytes_acknowledged, 0);
    assert!(f
        .service()
        .prepare_artifact_stage(
            Uuid::new_v4(),
            &manifest,
            f.destination(),
            RollbackReferences::default()
        )
        .is_err());
    assert_eq!(fs::read(f.file(id)).unwrap(), &BYTES[..1]);
}

#[test]
fn lost_sync_outcome_is_not_settled_by_matching_artifact_content() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    owner.reserve().unwrap();
    owner.write_chunk(0, BYTES).unwrap();
    staging_fs::FAULT.set(2);
    let receipt = owner.finish().unwrap();
    assert_eq!(receipt.status, ArtifactStageStatus::RecoveryRequired);
    assert_eq!(owner.finish().unwrap(), receipt);
    assert_eq!(fs::read(f.file(id)).unwrap(), BYTES);
}

#[test]
fn exclusive_paths_reject_symlinks_hardlinks_and_replaced_parent() {
    for change in ["symlink", "hardlink", "parent"] {
        let f = Fixture::new();
        let manifest = f.manifest(1, BYTES);
        let id = Uuid::new_v4();
        let mut owner = f.prepare(id, &manifest);
        owner.reserve().unwrap();
        let outside = f.directory.path().join("untouched");
        fs::write(&outside, b"original").unwrap();
        match change {
            "symlink" => symlink(&outside, f.file(id)).unwrap(),
            "hardlink" => {
                owner.write_chunk(0, &BYTES[..3]).unwrap();
                fs::hard_link(f.file(id), f.directory.path().join("linked")).unwrap();
            }
            _ => {
                fs::rename(&f.destination, f.directory.path().join("moved")).unwrap();
                fs::create_dir(&f.destination).unwrap();
                fs::set_permissions(&f.destination, fs::Permissions::from_mode(0o700)).unwrap();
            }
        }
        let offset = if change == "hardlink" { 3 } else { 0 };
        assert!(
            owner
                .write_chunk(offset, &BYTES[offset as usize..])
                .is_err(),
            "{change}"
        );
        assert_eq!(
            owner.finish().unwrap().status,
            ArtifactStageStatus::RecoveryRequired
        );
        assert_eq!(fs::read(outside).unwrap(), b"original");
    }
}

#[test]
fn current_manifest_change_stops_new_chunks_but_original_stop_remains() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    owner.reserve().unwrap();
    owner.write_chunk(0, &BYTES[..3]).unwrap();
    f.manifest(2, BYTES);
    assert!(owner.write_chunk(3, &BYTES[3..]).is_err());
    assert_eq!(
        owner.stop().unwrap().status,
        ArtifactStageStatus::RecoveryRequired
    );
    assert_eq!(fs::read(f.file(id)).unwrap(), &BYTES[..3]);
}

#[test]
fn missing_earlier_bodies_preserve_spent_identity_and_never_dispatch_again() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let first = Uuid::new_v4();
    for id in [first, Uuid::new_v4()] {
        let mut owner = f.prepare(id, &manifest);
        owner.reserve().unwrap();
        owner.write_chunk(0, BYTES).unwrap();
        owner.finish().unwrap();
    }
    let sql = rusqlite::Connection::open(f.directory.path().join("staging.db")).unwrap();
    sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
        .unwrap();
    sql.pragma_update(None, "foreign_keys", "OFF").unwrap();
    for suffix in ["intent", "terminal"] {
        sql.execute(
            "DELETE FROM commands WHERE command_id=?1",
            [format!("release-staging:{first}:{suffix}")],
        )
        .unwrap();
    }
    assert!(f.service().inspect_artifact_stage(first).is_err());
    assert!(f
        .service()
        .prepare_artifact_stage(
            first,
            &manifest,
            f.destination(),
            RollbackReferences::default()
        )
        .is_err());
    assert_eq!(fs::read(f.file(first)).unwrap(), BYTES);
}

#[test]
fn independent_stop_handle_fences_future_bytes_without_touching_the_file() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    owner.reserve().unwrap();
    owner.stop_handle().cancel();
    assert!(owner.write_chunk(0, BYTES).is_err());
    assert!(!f.file(id).exists());
    assert_eq!(
        owner.stop().unwrap().status,
        ArtifactStageStatus::RecoveryRequired
    );
}

#[test]
fn missing_or_rolled_back_current_head_cannot_dispatch_the_live_owner() {
    for rollback in [false, true] {
        let f = Fixture::new();
        let manifest = f.manifest(1, BYTES);
        let mut first = f.prepare(Uuid::new_v4(), &manifest);
        first.reserve().unwrap();
        let old = f
            .store
            .load_projection("application.release-artifact-staging.v1")
            .unwrap()
            .unwrap();
        first.write_chunk(0, BYTES).unwrap();
        first.finish().unwrap();
        let id = Uuid::new_v4();
        let mut second = f.prepare(id, &manifest);
        second.reserve().unwrap();
        let sql = rusqlite::Connection::open(f.directory.path().join("staging.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        sql.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if rollback {
            sql.execute(
                "UPDATE projections SET revision=?1,value_json=?2 WHERE projection_key=?3",
                rusqlite::params![
                    old.revision,
                    serde_json::to_string(&old.value).unwrap(),
                    "application.release-artifact-staging.v1"
                ],
            )
            .unwrap();
        } else {
            sql.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                ["application.release-artifact-staging.v1"],
            )
            .unwrap();
        }
        assert!(second.write_chunk(0, BYTES).is_err());
        assert!(!f.file(id).exists());
        assert!(second.finish().is_err());
    }
}

#[test]
fn bounded_spent_identity_index_refuses_capacity_without_eviction_or_new_effect() {
    let f = Fixture::new();
    let manifest = f.manifest(1, BYTES);
    let mut first = None;
    for index in 0..staging_journal::MAX_RETAINED {
        let id = Uuid::new_v4();
        let mut owner = f.prepare(id, &manifest);
        owner.reserve().unwrap();
        owner.write_chunk(0, BYTES).unwrap();
        let receipt = owner.finish().unwrap();
        if index == 0 {
            first = Some(receipt);
        }
    }
    let first = first.unwrap();
    assert_eq!(
        f.service()
            .inspect_artifact_stage(first.request_id)
            .unwrap(),
        Some(first)
    );
    let refused = Uuid::new_v4();
    assert!(f
        .service()
        .prepare_artifact_stage(
            refused,
            &manifest,
            f.destination(),
            RollbackReferences::default()
        )
        .is_err());
    assert!(!f.file(refused).exists());
    assert_eq!(
        fs::read_dir(&f.destination).unwrap().count(),
        staging_journal::MAX_RETAINED
    );
}

#[test]
fn original_rollback_references_remain_inspectable_without_preservation_authority() {
    let f = Fixture::new();
    let app = f.directory.path().join("backup-source");
    fs::create_dir(&app).unwrap();
    fs::set_permissions(&app, fs::Permissions::from_mode(0o700)).unwrap();
    drop(Store::open(app.join("projects.db"), &[71; 32]).unwrap());
    drop(codeswitch_storage::BlobStore::open(app.join("blobs"), &[71; 32]).unwrap());
    let package = f.directory.path().join("rollback-package");
    let backup_id = Uuid::new_v4();
    let mut source = codeswitch_storage::OfflineBackupSource::open_existing(
        &app,
        &[71; 32],
        codeswitch_storage::BackupOptions::default(),
    )
    .unwrap();
    source.write_package(backup_id, &package).unwrap();
    drop(source);
    let backup = inspect_rollback_backup(
        &package,
        &[71; 32],
        codeswitch_storage::BackupOptions::default(),
    )
    .unwrap();
    let bundle = f
        .directory
        .path()
        .canonicalize()
        .unwrap()
        .join("retained.app");
    let refs = RollbackReferences::from_native_observations(
        Some((bundle.clone(), "b".repeat(64))),
        Some(&backup),
    )
    .unwrap();
    let manifest = f.manifest(1, BYTES);
    let id = Uuid::new_v4();
    let mut owner = f
        .service()
        .prepare_artifact_stage(id, &manifest, f.destination(), refs)
        .unwrap();
    owner.reserve().unwrap();
    drop(owner);
    let detail = f
        .service()
        .inspect_artifact_stage_details(id)
        .unwrap()
        .unwrap();
    assert_eq!(detail.rollback.bundle_path, Some(bundle.clone()));
    assert_eq!(detail.rollback.bundle_evidence_digest, Some("b".repeat(64)));
    let observation = detail.rollback.backup.unwrap();
    assert_eq!(observation.request_id, backup_id);
    assert!(observation.requires_original_upgrade_binding && observation.requires_reauthentication);
    assert!(!detail.rollback.bundle_preservation_verified);
    assert!(!detail.rollback.upgrade_binding_verified);
    assert!(detail.recovery_required);
    assert!(!detail.execution_available);
    assert!(
        !bundle.exists(),
        "saving a reference does not preserve a bundle"
    );
    assert!(
        !f.file(id).exists(),
        "inspection never opens an artifact writer"
    );
}
