use super::super::{bundle_policy as policy, ArtifactStagingDirectory, RollbackReferences};
use super::*;
use codeswitch_storage::Store;
use sha2::{Digest, Sha256};
use std::{
    fs::{self, File},
    io::Write,
    os::unix::fs::PermissionsExt,
    path::PathBuf,
};

static PUBLISHER: super::super::NativeBundlePublisher = super::super::NativeBundlePublisher {
    team: "TEST000001",
    helper_identifier: "fixture-helper",
};
#[test]
fn completed_preparation_revalidates_with_held_guard_and_rejects_foreign_store() {
    let f = Fixture::new();
    let bytes = archive(|_| {});
    let mut stage = f.stage(&bytes);
    let mut owner = stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .unwrap();
    let receipt = owner
        .run_once(|o| {
            let tree = extract(o)?;
            o.completed = bundle_commands::CHECKS;
            Ok(tree)
        })
        .unwrap();
    let guard = f.store.dispatch_guard().unwrap();
    owner.revalidate_with_dispatch(&guard).unwrap();
    assert_eq!(owner.compatibility_with_dispatch(&guard).unwrap(), None);
    drop(guard);
    let other = Fixture::new();
    let guard = other.store.dispatch_guard().unwrap();
    assert!(owner.revalidate_with_dispatch(&guard).is_err());
    assert!(owner.compatibility_with_dispatch(&guard).is_err());
    drop(guard);
    assert_eq!(
        f.service()
            .inspect_bundle_preparation(receipt.request_id)
            .unwrap(),
        Some(receipt)
    );
}
#[test]
fn guarded_preparation_rechecks_original_staged_archive_and_candidate_tree() {
    for candidate in [false, true] {
        let f = Fixture::new();
        let bytes = archive(|_| {});
        let mut stage = f.stage(&bytes);
        let mut owner = stage
            .prepare_bundle(&f.session, f.helper.clone(), trust())
            .unwrap();
        owner
            .run_once(|o| {
                let tree = extract(o)?;
                o.completed = bundle_commands::CHECKS;
                Ok(tree)
            })
            .unwrap();
        let path = if candidate {
            owner.tree.as_ref().unwrap().path().join(policy::INFO)
        } else {
            f.path
                .join(super::super::staging_fs::leaf(owner.request_id()))
        };
        fs::write(path, b"changed after original verification").unwrap();
        let guard = f.store.dispatch_guard().unwrap();
        assert!(owner.revalidate_with_dispatch(&guard).is_err());
    }
}
pub(super) fn trust() -> NativeBundleTrust {
    NativeBundleTrust::pinned(&PUBLISHER)
}
pub(super) fn archive(extra: impl FnOnce(&mut tar::Builder<Vec<u8>>)) -> Vec<u8> {
    let mut tar = tar::Builder::new(Vec::new());
    for path in [
        policy::APP,
        "CodeSwitchOS.app/Contents",
        "CodeSwitchOS.app/Contents/MacOS",
    ] {
        entry(&mut tar, path, tar::EntryType::Directory, 0o755, &[]);
    }
    let mut macho = vec![0; 32];
    macho[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
    macho[4..8].copy_from_slice(&[0x0c, 0, 0, 1]);
    macho[12] = 2;
    for path in [policy::MAIN, policy::HELPER] {
        entry(&mut tar, path, tar::EntryType::Regular, 0o755, &macho);
    }
    entry(
        &mut tar,
        policy::INFO,
        tar::EntryType::Regular,
        0o644,
        b"synthetic plist; not executed",
    );
    extra(&mut tar);
    tar.finish().unwrap();
    gzip(&tar.into_inner().unwrap())
}
fn gzip(bytes: &[u8]) -> Vec<u8> {
    let mut gzip = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::fast());
    gzip.write_all(bytes).unwrap();
    gzip.finish().unwrap()
}
fn entry(
    tar: &mut tar::Builder<Vec<u8>>,
    path: &str,
    kind: tar::EntryType,
    mode: u32,
    body: &[u8],
) {
    let mut h = tar::Header::new_ustar();
    h.set_path(path).unwrap();
    h.set_entry_type(kind);
    h.set_mode(mode);
    h.set_size(body.len() as u64);
    h.set_cksum();
    tar.append(&h, body).unwrap();
}
pub(super) struct Fixture {
    pub(super) _dir: tempfile::TempDir,
    pub(super) store: Store,
    pub(super) session: CoreSession,
    path: PathBuf,
    pub(super) helper: MeasuredExecutable,
}
impl Fixture {
    pub(super) fn new() -> Self {
        let dir = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = dir.path().canonicalize().unwrap();
        let path = root.join("stage");
        fs::create_dir(&path).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
        let helper = root.join("measured-helper");
        fs::write(&helper, b"#!/bin/sh\nexit 2\n").unwrap();
        fs::set_permissions(&helper, fs::Permissions::from_mode(0o700)).unwrap();
        let helper = codeswitch_providers::qualification::measure_runtime_file(&helper)
            .unwrap()
            .runtime()
            .clone();
        let store = Store::open(root.join("bundle.db"), &[71; 32]).unwrap();
        let session = ExecutionAuthority::new(&store)
            .begin_core("bundle-fixture", 0)
            .unwrap()
            .session;
        Self {
            _dir: dir,
            store,
            session,
            path,
            helper,
        }
    }
    pub(super) fn service(&self) -> ReleaseUpdateService<'_> {
        ReleaseUpdateService::with_native_trust(
            &self.store,
            super::super::tests::installation(),
            super::super::tests::trust(),
        )
    }
    pub(super) fn stage(&self, bytes: &[u8]) -> ArtifactStage<'_> {
        self.staged(bytes, true)
    }
    fn staged(&self, bytes: &[u8], complete: bool) -> ArtifactStage<'_> {
        let mut payload = super::super::tests::payload(1);
        payload.issued_at_ms = super::super::now() - 1000;
        payload.expires_at_ms = super::super::now() + 3_600_000;
        payload.artifact.size_bytes = bytes.len() as u64;
        payload.artifact.sha256 = format!("{:x}", Sha256::digest(bytes));
        let manifest = self
            .service()
            .accept_manifest(Uuid::new_v4(), &super::super::tests::sign(payload))
            .unwrap();
        let mut stage = self
            .service()
            .prepare_artifact_stage(
                Uuid::new_v4(),
                &manifest,
                ArtifactStagingDirectory::from_private_directory(
                    &self.path,
                    File::open(&self.path).unwrap(),
                )
                .unwrap(),
                RollbackReferences::default(),
            )
            .unwrap();
        stage.reserve().unwrap();
        let mut offset = 0;
        for chunk in bytes.chunks(super::super::staging_fs::CHUNK_BYTES) {
            stage.write_chunk(offset, chunk).unwrap();
            offset += chunk.len() as u64;
        }
        if complete {
            assert_eq!(
                stage.finish().unwrap().status,
                super::super::ArtifactStageStatus::Verified
            );
        }
        stage
    }
}
pub(super) fn extract(owner: &mut BundlePreparation<'_>) -> Result<PreparedTreeObservation> {
    let stop = owner.source.stop.clone();
    let gate = Gate {
        service: &owner.service,
        claim: &owner.claim,
        stop: &stop,
        deadline: owner.deadline,
        live_download: owner.source.live_download(),
    };
    owner.tree = Some(
        gate.run(|| PreparedTree::create(owner.source.directory, owner.claim.intent.request_id))?,
    );
    let tree = owner.tree.as_mut().unwrap();
    super::super::bundle_archive::extract(&mut owner.source, tree, &gate)?;
    tree.seal(owner.source.directory, &gate)
}
#[test]
fn strict_archive_preserves_original_tree_and_lost_terminal_ack_never_reextracts() {
    let f = Fixture::new();
    let mut stage = f.stage(&archive(|_| {}));
    let id = stage.request_id();
    let mut owner = stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .unwrap();
    let calls = std::cell::Cell::new(0);
    FAULT.set(2);
    assert!(owner
        .run_once(|o| {
            calls.set(calls.get() + 1);
            let tree = extract(o)?;
            o.completed = bundle_commands::CHECKS;
            Ok(tree)
        })
        .is_err());
    let saved = f.service().inspect_bundle_preparation(id).unwrap().unwrap();
    assert_eq!(saved.status, BundlePreparationStatus::Verified);
    assert_eq!(owner.recover_original_result().unwrap(), saved);
    assert_eq!(calls.get(), 1);
    assert!(owner.run().is_err());
    let root = owner.tree.as_ref().unwrap().path();
    assert!(root.join(policy::MAIN).is_file());
    assert!(!saved.execution_available);
}
#[test]
fn extraction_failure_preserves_partial_tree_and_recovery_never_adopts_matching_bytes() {
    let f = Fixture::new();
    let bytes = archive(|tar| {
        entry(
            tar,
            policy::MAIN,
            tar::EntryType::Regular,
            0o755,
            b"duplicate",
        )
    });
    let mut stage = f.stage(&bytes);
    let id = stage.request_id();
    let mut owner = stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .unwrap();
    let saved = owner.run_once(extract).unwrap();
    assert_eq!(saved.status, BundlePreparationStatus::RecoveryRequired);
    assert!(owner.tree.is_some());
    assert_eq!(owner.recover_original_result().unwrap(), saved);
    assert!(owner.run().is_err());
    drop(owner);
    assert!(stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .is_err());
    assert_eq!(
        f.service().inspect_bundle_preparation(id).unwrap(),
        Some(saved)
    );
}
#[test]
fn links_devices_extensions_and_foreign_architectures_are_not_extracted_as_regular_files() {
    for kind in [
        tar::EntryType::Symlink,
        tar::EntryType::Link,
        tar::EntryType::Char,
        tar::EntryType::Fifo,
        tar::EntryType::GNULongName,
        tar::EntryType::XHeader,
    ] {
        let f = Fixture::new();
        let bytes = archive(|tar| {
            entry(
                tar,
                "CodeSwitchOS.app/Contents/unsupported",
                kind,
                0o644,
                &[],
            )
        });
        let mut stage = f.stage(&bytes);
        let mut owner = stage
            .prepare_bundle(&f.session, f.helper.clone(), trust())
            .unwrap();
        assert_eq!(
            owner.run_once(extract).unwrap().status,
            BundlePreparationStatus::RecoveryRequired
        );
    }
    for magic in [[0xca, 0xfe, 0xba, 0xbe], [0xcf, 0xfa, 0xed, 0xfe]] {
        let mut header = [0; 32];
        header[..4].copy_from_slice(&magic);
        header[4..8].copy_from_slice(&[7, 0, 0, 1]);
        header[12] = 2;
        assert!(policy::arm64(&header).is_err());
    }
}
#[test]
fn gzip_concatenation_checksum_damage_and_hidden_tar_tail_are_rejected() {
    let valid = archive(|_| {});
    for variant in 0..3 {
        let mut bytes = valid.clone();
        match variant {
            0 => bytes.extend(&valid),
            1 => {
                let n = bytes.len();
                bytes[n - 8] ^= 1;
            }
            _ => bytes.push(1),
        }
        let f = Fixture::new();
        let mut stage = f.stage(&bytes);
        let mut owner = stage
            .prepare_bundle(&f.session, f.helper.clone(), trust())
            .unwrap();
        assert_eq!(
            owner.run_once(extract).unwrap().status,
            BundlePreparationStatus::RecoveryRequired
        );
    }
}
#[test]
fn unsupported_paths_and_case_aliases_cannot_reach_an_outside_destination() {
    for raw in [
        b"/tmp/escape".as_slice(),
        b"CodeSwitchOS.app/../escape",
        b"CodeSwitchOS.app/a\\b",
        b"CodeSwitchOS.app/./file",
        b"CodeSwitchOS.app//file",
        b"CodeSwitchOS.app/._resource",
    ] {
        assert!(policy::path(raw, false).is_err());
    }
    let f = Fixture::new();
    let bytes = archive(|tar| {
        entry(
            tar,
            "CodeSwitchOS.app/Contents/INFO.plist",
            tar::EntryType::Regular,
            0o644,
            b"case alias",
        )
    });
    let mut stage = f.stage(&bytes);
    let mut owner = stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .unwrap();
    assert_eq!(
        owner.run_once(extract).unwrap().status,
        BundlePreparationStatus::RecoveryRequired
    );
}
#[test]
fn stop_and_replaced_core_prevent_first_exclusive_tree_creation() {
    for stop in [false, true] {
        let f = Fixture::new();
        let mut stage = f.stage(&archive(|_| {}));
        let id = stage.request_id();
        let mut owner = stage
            .prepare_bundle(&f.session, f.helper.clone(), trust())
            .unwrap();
        if stop {
            owner.stop_handle().cancel();
        } else {
            let authority = ExecutionAuthority::new(&f.store);
            authority
                .begin_core("new-core", authority.snapshot().unwrap().revision)
                .unwrap();
        }
        assert!(owner.run_once(extract).is_err());
        assert!(!f.path.join(super::super::bundle_fs::leaf(id)).exists());
        assert!(f
            .service()
            .inspect_bundle_preparation(id)
            .unwrap()
            .is_none());
    }
}
#[test]
fn post_check_mutation_and_extra_file_do_not_become_verified_history() {
    for mutation in 0..3 {
        let f = Fixture::new();
        let mut stage = f.stage(&archive(|_| {}));
        let mut owner = stage
            .prepare_bundle(&f.session, f.helper.clone(), trust())
            .unwrap();
        let receipt = owner
            .run_once(|o| {
                extract(o)?;
                let tree = o.tree.as_ref().unwrap();
                match mutation {
                    0 => fs::write(tree.path().join(policy::MAIN), b"changed").unwrap(),
                    1 => fs::write(tree.path().join("unexpected"), b"extra").unwrap(),
                    _ => {
                        // Byte/inode equality after a directory rename and
                        // restoration cannot prove the command saw this tree.
                        let original = tree.path().join("CodeSwitchOS.app/Contents");
                        let displaced = tree.path().join("CodeSwitchOS.app/displaced");
                        fs::rename(&original, &displaced).unwrap();
                        fs::rename(&displaced, &original).unwrap();
                    }
                }
                let gate = Gate {
                    service: &o.service,
                    claim: &o.claim,
                    stop: &o.source.stop,
                    deadline: o.deadline,
                    live_download: o.source.live_download(),
                };
                tree.verify(o.source.directory, &gate)
            })
            .unwrap();
        assert_eq!(receipt.status, BundlePreparationStatus::RecoveryRequired);
    }
}

#[test]
fn lost_claim_ack_resumes_only_same_live_owner_without_duplicate_extraction() {
    let f = Fixture::new();
    let mut stage = f.stage(&archive(|_| {}));
    let id = stage.request_id();
    let mut owner = stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .unwrap();
    FAULT.set(1);
    assert!(owner
        .run_once(|_| panic!("claim ACK was not observed"))
        .is_err());
    assert!(!f.path.join(super::super::bundle_fs::leaf(id)).exists());
    assert_eq!(
        f.service()
            .inspect_bundle_preparation(id)
            .unwrap()
            .unwrap()
            .status,
        BundlePreparationStatus::Claimed
    );
    let calls = std::cell::Cell::new(0);
    let receipt = owner
        .run_once(|o| {
            calls.set(calls.get() + 1);
            let tree = extract(o)?;
            o.completed = bundle_commands::CHECKS;
            Ok(tree)
        })
        .unwrap();
    assert_eq!(receipt.status, BundlePreparationStatus::Verified);
    assert_eq!(calls.get(), 1);
    assert!(owner
        .run_once(|_| panic!("original extraction was already consumed"))
        .is_err());
}

#[test]
fn missing_preparation_head_or_original_body_cannot_resume_live_effects() {
    for body in [false, true] {
        let f = Fixture::new();
        let mut stage = f.stage(&archive(|_| {}));
        let id = stage.request_id();
        let mut owner = stage
            .prepare_bundle(&f.session, f.helper.clone(), trust())
            .unwrap();
        owner.reserve().unwrap();
        let sql = rusqlite::Connection::open(f._dir.path().join("bundle.db")).unwrap();
        sql.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        sql.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if body {
            sql.execute(
                "DELETE FROM commands WHERE command_id=?1",
                [format!("release-preparation:{id}:intent")],
            )
            .unwrap();
        } else {
            sql.execute(
                "DELETE FROM projections WHERE projection_key=?1",
                ["application.release-bundle-preparation.v1"],
            )
            .unwrap();
        }
        assert!(f.service().inspect_bundle_preparation(id).is_err());
        assert!(owner
            .run_once(|_| panic!("missing original proof must not dispatch"))
            .is_err());
        assert!(!f.path.join(super::super::bundle_fs::leaf(id)).exists());
    }
}

#[test]
fn strict_size_mode_and_complete_padding_bounds_refuse_before_file_creation() {
    for variant in 0..3 {
        let mut tar = Vec::new();
        let mut h = tar::Header::new_ustar();
        h.set_path(policy::APP).unwrap();
        h.set_entry_type(tar::EntryType::Directory);
        h.set_mode(if variant == 1 { 0o4755 } else { 0o755 });
        h.set_size(if variant == 0 {
            policy::MAX_FILE + 1
        } else {
            0
        });
        h.set_cksum();
        tar.extend(h.as_bytes());
        if variant < 2 {
            tar.resize(tar.len() + 1024, 0);
        }
        let f = Fixture::new();
        let mut stage = f.stage(&gzip(&tar));
        let mut owner = stage
            .prepare_bundle(&f.session, f.helper.clone(), trust())
            .unwrap();
        let receipt = owner.run_once(extract).unwrap();
        assert_eq!(receipt.status, BundlePreparationStatus::RecoveryRequired);
        assert!(!owner
            .tree
            .as_ref()
            .unwrap()
            .path()
            .join(policy::MAIN)
            .exists());
    }
}
#[test]
fn production_trust_absence_and_unverified_original_stage_cannot_prepare() {
    let f = Fixture::new();
    let mut stage = f.stage(&archive(|_| {}));
    assert!(stage
        .prepare_bundle(
            &f.session,
            f.helper.clone(),
            super::super::PRODUCTION_BUNDLE_TRUST
        )
        .is_err());
    let other = Fixture::new();
    let mut incomplete = other.staged(&archive(|_| {}), false);
    assert!(incomplete
        .prepare_bundle(&other.session, other.helper.clone(), trust())
        .is_err());
}
#[test]
fn signature_requirements_bind_developer_id_team_and_identifiers_not_display_output() {
    let f = Fixture::new();
    let mut stage = f.stage(&archive(|_| {}));
    let owner = stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .unwrap();
    for step in 0..bundle_commands::CHECKS {
        let (tool, args, expected) = bundle_commands::configuration(
            &owner.claim,
            PathBuf::from("/private/synthetic").as_path(),
            step,
        )
        .unwrap();
        assert!(!args
            .iter()
            .any(|a| matches!(a.as_str(), "--sign" | "--force" | "--display")));
        if step < 2 {
            assert_eq!(tool, 0);
            let requirement = &args[args.iter().position(|a| a == "-R").unwrap() + 1];
            assert!(requirement.contains("TEST000001"));
            assert!(requirement.contains("1.2.840.113635.100.6.1.13"));
            assert!(expected.is_empty());
        } else {
            assert_eq!(tool, 1);
            assert_eq!(&args[3..5], &["-expect", "string"]);
            assert!(expected.ends_with(b"\n"));
        }
    }
}

#[test]
fn lost_preparation_claim_can_be_observed_without_repeating_the_reservation_or_extraction() {
    let f = Fixture::new();
    let mut stage = f.stage(&archive(|_| {}));
    let id = stage.request_id();
    let mut owner = stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .unwrap();
    FAULT.set(1);
    assert!(owner
        .run_once(|_| panic!("lost claim cannot extract"))
        .is_err());
    let saved = f.service().inspect_bundle_preparation(id).unwrap().unwrap();
    assert_eq!(saved.status, BundlePreparationStatus::Claimed);
    for _ in 0..3 {
        assert_eq!(owner.recover_original_result().unwrap(), saved);
        assert!(!owner.started && owner.tree.is_none() && owner.command.is_none());
    }
    assert_eq!(owner.stop().unwrap(), saved);
    assert!(owner.source.stop.is_cancelled());
    assert_eq!(
        f.service().inspect_bundle_preparation(id).unwrap(),
        Some(saved)
    );
    assert!(!f.path.join(super::super::bundle_fs::leaf(id)).exists());
}

#[test]
fn never_submitted_preparation_has_no_recoverable_claim_or_file_effect() {
    let f = Fixture::new();
    let mut stage = f.stage(&archive(|_| {}));
    let id = stage.request_id();
    let mut owner = stage
        .prepare_bundle(&f.session, f.helper.clone(), trust())
        .unwrap();
    assert!(owner.recover_original_result().is_err());
    assert!(owner.stop().is_err());
    assert!(f
        .service()
        .inspect_bundle_preparation(id)
        .unwrap()
        .is_none());
    assert!(!f.path.join(super::super::bundle_fs::leaf(id)).exists());
}

#[path = "bundle_tree_owner_tests.rs"]
mod tree_owner_tests;
