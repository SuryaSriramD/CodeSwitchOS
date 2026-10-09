use super::*;
use crate::execution::ExecutionAuthority;
use codeswitch_storage::Store;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    os::unix::fs::PermissionsExt,
    path::PathBuf,
};

const BYTES: &[u8] = b"synthetic original release transport bytes";
struct Fixture {
    directory: tempfile::TempDir,
    destination: PathBuf,
    store: Store,
    session: CoreSession,
    helper: MeasuredExecutable,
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
        let helper = directory
            .path()
            .canonicalize()
            .unwrap()
            .join("fixture-helper");
        fs::write(&helper, b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let helper = codeswitch_providers::qualification::measure_runtime_file(&helper)
            .unwrap()
            .runtime()
            .clone();
        let store = Store::open(directory.path().join("download.db"), &[71; 32]).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("release-fixture-core", 0)
            .unwrap()
            .session;
        Self {
            directory,
            destination,
            store,
            session,
            helper,
        }
    }
    fn service(&self) -> ReleaseUpdateService<'_> {
        ReleaseUpdateService::with_native_trust(
            &self.store,
            super::super::tests::installation(),
            super::super::tests::trust(),
        )
    }
    fn manifest(&self, generation: u64) -> ReleaseReceipt {
        let mut payload = super::super::tests::payload(generation);
        payload.schema = 2;
        payload.download = Some(super::super::GitHubReleaseAsset {
            api_url: "https://api.github.com/repos/fixture/release/releases/assets/42".into(),
        });
        payload.issued_at_ms = super::super::now() - 1000;
        payload.expires_at_ms = super::super::now() + 3_600_000;
        payload.artifact.sha256 = format!("{:x}", Sha256::digest(BYTES));
        payload.artifact.size_bytes = BYTES.len() as u64;
        self.service()
            .accept_manifest(Uuid::new_v4(), &super::super::tests::sign(payload))
            .unwrap()
    }
    fn prepare(&self, id: Uuid, manifest: &ReleaseReceipt) -> ReleaseDownload<'_> {
        self.service()
            .prepare_release_download(
                &self.session,
                id,
                manifest,
                ArtifactStagingDirectory::from_private_directory(
                    &self.destination,
                    File::open(&self.destination).unwrap(),
                )
                .unwrap(),
                RollbackReferences::default(),
                self.helper.clone(),
            )
            .unwrap()
    }
    fn file(&self, id: Uuid) -> PathBuf {
        self.destination.join(super::super::staging_fs::leaf(id))
    }
}

#[test]
fn one_original_submission_and_lost_terminal_ack_never_resubmit_transport() {
    let f = Fixture::new();
    let manifest = f.manifest(1);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    let calls = std::cell::Cell::new(0);
    super::super::staging::FAULT.set(2);
    assert!(owner
        .run_once(|owner| {
            owner.stage.download_guard(|| {
                calls.set(calls.get() + 1);
                Ok(())
            })?;
            owner.stage.write_chunk(0, BYTES)?;
            Ok(())
        })
        .is_err());
    assert_eq!(calls.get(), 1);
    let original = f.service().inspect_artifact_stage(id).unwrap().unwrap();
    assert_eq!(original.status, super::super::ArtifactStageStatus::Verified);
    assert!(owner
        .run_once(|_| {
            calls.set(999);
            Ok(())
        })
        .is_err());
    assert_eq!(owner.recover_original_result().unwrap(), original);
    assert_eq!(calls.get(), 1);
    assert_eq!(fs::read(f.file(id)).unwrap(), BYTES);
    let detail = f
        .service()
        .inspect_artifact_stage_details(id)
        .unwrap()
        .unwrap();
    assert_eq!(detail.download.unwrap().core_instance, f.session.instance());
    assert!(!detail.execution_available);
}

#[test]
fn interrupted_submission_keeps_matching_bytes_unknown_and_never_reconstructs_owner() {
    let f = Fixture::new();
    let manifest = f.manifest(1);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    let receipt = owner
        .run_once(|owner| {
            owner.stage.write_chunk(0, BYTES)?;
            panic!("synthetic lost transfer result")
        })
        .unwrap();
    assert_eq!(
        receipt.status,
        super::super::ArtifactStageStatus::RecoveryRequired
    );
    assert!(owner.run().is_err());
    assert_eq!(owner.recover_original_result().unwrap(), receipt);
    drop(owner);
    assert_eq!(fs::read(f.file(id)).unwrap(), BYTES);
    let reopened = Store::open(f.directory.path().join("download.db"), &[71; 32]).unwrap();
    let service = ReleaseUpdateService::with_native_trust(
        &reopened,
        super::super::tests::installation(),
        super::super::tests::trust(),
    );
    assert_eq!(service.inspect_artifact_stage(id).unwrap(), Some(receipt));
    assert!(service
        .prepare_release_download(
            &f.session,
            id,
            &manifest,
            ArtifactStagingDirectory::from_private_directory(
                &f.destination,
                File::open(&f.destination).unwrap()
            )
            .unwrap(),
            RollbackReferences::default(),
            f.helper.clone()
        )
        .is_err());
}

#[test]
fn current_manifest_and_core_are_rechecked_before_transport_effects() {
    for change_core in [false, true] {
        let f = Fixture::new();
        let manifest = f.manifest(1);
        let id = Uuid::new_v4();
        let mut owner = f.prepare(id, &manifest);
        let calls = std::cell::Cell::new(0);
        let receipt = owner
            .run_once(|owner| {
                if change_core {
                    let authority = ExecutionAuthority::new(&f.store);
                    authority.begin_core("replacement-core", authority.snapshot()?.revision)?;
                } else {
                    f.manifest(2);
                }
                owner.stage.download_guard(|| {
                    calls.set(1);
                    Ok(())
                })
            })
            .unwrap();
        assert_eq!(calls.get(), 0);
        assert!(!f.file(id).exists());
        assert_eq!(
            receipt.status,
            super::super::ArtifactStageStatus::RecoveryRequired
        );
        assert_eq!(owner.recover_original_result().unwrap(), receipt);
    }
}

#[test]
fn sticky_stop_prevents_first_dns_or_http_submission() {
    let f = Fixture::new();
    let manifest = f.manifest(1);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    owner.stop_handle().cancel();
    let calls = std::cell::Cell::new(0);
    assert!(owner
        .run_once(|_| {
            calls.set(1);
            Ok(())
        })
        .is_err());
    assert_eq!(calls.get(), 0);
    assert!(!f.file(id).exists());
    assert!(f.service().inspect_artifact_stage(id).unwrap().is_none());
}

#[test]
fn one_pending_future_is_cancelled_without_being_recreated_or_polled_again() {
    let f = Fixture::new();
    let manifest = f.manifest(1);
    let id = Uuid::new_v4();
    let mut owner = f.prepare(id, &manifest);
    let polls = std::cell::Cell::new(0);
    let receipt = owner
        .run_once(|owner| {
            let stop = owner.stop_handle();
            let pending = std::future::poll_fn(|_| {
                polls.set(polls.get() + 1);
                stop.cancel();
                std::task::Poll::<std::result::Result<(), reqwest::Error>>::Pending
            });
            owner.wait(pending)
        })
        .unwrap();
    let observed = polls.get();
    assert!(observed > 0);
    assert_eq!(
        receipt.status,
        super::super::ArtifactStageStatus::RecoveryRequired
    );
    assert!(owner.run().is_err());
    assert_eq!(polls.get(), observed);
    assert!(!f.file(id).exists());
}

#[path = "download_preparation_tests.rs"]
mod preparation;
