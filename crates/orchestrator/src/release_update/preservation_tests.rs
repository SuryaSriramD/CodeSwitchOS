use super::super::tests::{archive, extract, trust, Fixture};
use super::*;
use crate::release_update::bundle_policy as policy;
use std::{
    fs::{self, File},
    os::unix::fs::{symlink, PermissionsExt},
    path::{Path, PathBuf},
};
struct ReadGate;
impl EffectGate for ReadGate {
    fn run<T>(&self, f: impl FnOnce() -> Result<T>) -> Result<T> {
        f()
    }
}
fn fixture_source(f: &Fixture) -> PathBuf {
    let parent = fs::canonicalize(f._dir.path()).unwrap().join("installed");
    let app = parent.join(policy::APP);
    fs::create_dir_all(app.join("Contents/MacOS")).unwrap();
    let mut header = vec![0; 32];
    header[..4].copy_from_slice(&[0xcf, 0xfa, 0xed, 0xfe]);
    header[4..8].copy_from_slice(&[0x0c, 0, 0, 1]);
    header[12] = 2;
    for path in [policy::MAIN, policy::HELPER] {
        let path = parent.join(path);
        fs::write(&path, &header).unwrap();
        fs::set_permissions(path, fs::Permissions::from_mode(0o755)).unwrap();
    }
    fs::write(parent.join(policy::INFO), "fixture only; no real signature").unwrap();
    parent
}
fn destination(f: &Fixture) -> ArtifactStagingDirectory {
    let path = fs::canonicalize(f._dir.path()).unwrap().join("retained");
    fs::create_dir(&path).unwrap();
    fs::set_permissions(&path, fs::Permissions::from_mode(0o700)).unwrap();
    ArtifactStagingDirectory::from_private_directory(&path, File::open(&path).unwrap()).unwrap()
}
fn prepared<'a>(stage: &'a mut ArtifactStage<'_>, f: &Fixture) -> BundlePreparation<'a> {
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
    owner
}
fn copy_fixture(owner: &mut PreviousBundlePreservation<'_, '_>) -> Result<PreparedTreeObservation> {
    // Contract/journal fixture only: never claim actual signature qualification.
    let stop = owner.preparation.source.stop.clone();
    let gate = PreservationGate {
        service: &owner.preparation.service,
        record: &owner.claim,
        stop: &stop,
        deadline: owner.deadline,
    };
    owner.tree =
        Some(gate.run(|| PreparedTree::create(&owner.destination, owner.claim.intent.request_id))?);
    let tree = owner.tree.as_mut().unwrap();
    owner.source.copy_into(tree, &gate)?;
    owner.completed = bundle_commands::CHECKS * 2;
    tree.seal(&owner.destination, &gate)
}
fn captured(parent: &Path) -> InstalledSource {
    InstalledSource::capture_fixture(&parent.join(policy::MAIN), &ReadGate).unwrap()
}
#[test]
fn retained_previous_capability_and_legacy_observation_reuse_one_original_guard() {
    let f = Fixture::new();
    let parent = fixture_source(&f);
    let source = captured(&parent);
    let destination = destination(&f);
    let mut stage = f.stage(&archive(|_| {}));
    let mut preparation = prepared(&mut stage, &f);
    let mut owner = preparation
        .prepare_previous_source(source, destination)
        .unwrap();
    owner.run_once(copy_fixture).unwrap();
    let guard = f.store.dispatch_guard().unwrap();
    {
        let live = owner.verified_with_dispatch(&guard).unwrap();
        live.revalidate_with_dispatch(&guard).unwrap();
        assert_eq!(live.compatibility_with_dispatch(&guard).unwrap(), None);
    }
    drop(guard);
    let other = Fixture::new();
    let guard = other.store.dispatch_guard().unwrap();
    assert!(owner.verified_with_dispatch(&guard).is_err());
}
#[test]
fn guarded_preservation_cannot_hide_changed_candidate_or_cancelled_original() {
    for stop in [false, true] {
        let f = Fixture::new();
        let parent = fixture_source(&f);
        let source = captured(&parent);
        let destination = destination(&f);
        let mut stage = f.stage(&archive(|_| {}));
        let mut preparation = prepared(&mut stage, &f);
        let mut owner = preparation
            .prepare_previous_source(source, destination)
            .unwrap();
        let receipt = owner.run_once(copy_fixture).unwrap();
        if stop {
            owner.preparation.source.stop.cancel();
        } else {
            fs::write(
                owner
                    .preparation
                    .tree
                    .as_ref()
                    .unwrap()
                    .path()
                    .join(policy::INFO),
                b"changed candidate",
            )
            .unwrap();
        }
        let guard = f.store.dispatch_guard().unwrap();
        assert!(owner.verified_with_dispatch(&guard).is_err());
        drop(guard);
        assert_eq!(
            f.service()
                .inspect_previous_bundle(receipt.request_id)
                .unwrap(),
            Some(receipt)
        );
    }
}
#[test]
fn original_capture_rejects_symlink_hardlink_special_and_writable_entries() {
    for mode in 0..4 {
        let f = Fixture::new();
        let parent = fixture_source(&f);
        let path = parent.join("CodeSwitchOS.app/Contents/foreign");
        match mode {
            0 => symlink(parent.join(policy::INFO), &path).unwrap(),
            1 => fs::hard_link(parent.join(policy::MAIN), &path).unwrap(),
            2 => {
                let name = std::ffi::CString::new(path.to_str().unwrap()).unwrap();
                assert_eq!(unsafe { libc::mkfifo(name.as_ptr(), 0o600) }, 0);
            }
            _ => {
                fs::write(&path, "writable").unwrap();
                fs::set_permissions(&path, fs::Permissions::from_mode(0o666)).unwrap();
            }
        }
        assert!(InstalledSource::capture_fixture(&parent.join(policy::MAIN), &ReadGate).is_err());
    }
}
#[test]
fn exact_content_restored_after_mutation_and_parent_rename_still_invalidates_source() {
    for mode in 0..2 {
        let f = Fixture::new();
        let parent = fixture_source(&f);
        let source = captured(&parent);
        std::thread::sleep(Duration::from_millis(2));
        if mode == 0 {
            let path = parent.join(policy::INFO);
            let bytes = fs::read(&path).unwrap();
            fs::write(&path, b"changed").unwrap();
            fs::write(path, bytes).unwrap();
        } else {
            let original = parent.join(policy::APP);
            let moved = parent.join("moved.app");
            fs::rename(&original, &moved).unwrap();
            fs::rename(moved, original).unwrap();
        }
        assert!(source.verify(&ReadGate).is_err());
    }
}
#[test]
fn copy_and_lost_terminal_ack_preserve_original_owner_without_recopy_or_adoption() {
    let f = Fixture::new();
    let parent = fixture_source(&f);
    let destination = destination(&f);
    let source = captured(&parent);
    let mut stage = f.stage(&archive(|_| {}));
    let mut preparation = prepared(&mut stage, &f);
    let mut owner = preparation
        .prepare_previous_source(source, destination)
        .unwrap();
    let id = owner.request_id();
    let calls = std::cell::Cell::new(0);
    FAULT.set(2);
    assert!(owner
        .run_once(|o| {
            calls.set(calls.get() + 1);
            copy_fixture(o)
        })
        .is_err());
    let saved = f.service().inspect_previous_bundle(id).unwrap().unwrap();
    assert_eq!(saved.status, PreviousBundleStatus::Preserved);
    assert!(!saved.execution_available);
    assert!(!saved.record_compatibility_proven);
    assert_eq!(owner.recover_original_result().unwrap(), saved);
    assert_eq!(calls.get(), 1);
    assert!(owner.verified().unwrap().revalidate().is_ok());
    // Legacy source bytes have no passive compatibility resource. A successful
    // original preservation receipt cannot manufacture format support.
    assert_eq!(owner.verified().unwrap().compatibility().unwrap(), None);
    assert!(owner.run().is_err());
    owner.preparation.source.stop.cancel();
    assert_eq!(owner.recover_original_result().unwrap(), saved);
    assert!(owner.verified().is_err());
}
#[test]
fn source_or_retained_mutation_after_success_prevents_capability_but_keeps_history() {
    for source in [true, false] {
        let f = Fixture::new();
        let parent = fixture_source(&f);
        let destination = destination(&f);
        let original = captured(&parent);
        let mut stage = f.stage(&archive(|_| {}));
        let mut preparation = prepared(&mut stage, &f);
        let mut owner = preparation
            .prepare_previous_source(original, destination)
            .unwrap();
        let receipt = owner.run_once(copy_fixture).unwrap();
        let path = if source {
            parent.join(policy::INFO)
        } else {
            owner.tree.as_ref().unwrap().path().join(policy::INFO)
        };
        fs::write(path, "changed").unwrap();
        assert!(owner.verified().is_err());
        assert_eq!(
            f.service()
                .inspect_previous_bundle(receipt.request_id)
                .unwrap(),
            Some(receipt)
        );
    }
}
#[test]
fn interrupted_original_copy_is_recovery_and_never_adopts_an_existing_directory() {
    let f = Fixture::new();
    let parent = fixture_source(&f);
    let destination = destination(&f);
    let source = captured(&parent);
    let mut stage = f.stage(&archive(|_| {}));
    let mut preparation = prepared(&mut stage, &f);
    let mut owner = preparation
        .prepare_previous_source(source, destination)
        .unwrap();
    let collision = owner
        .destination
        .observation()
        .path
        .join(crate::release_update::bundle_fs::leaf(owner.request_id()));
    fs::create_dir(&collision).unwrap();
    let saved = owner.run_once(copy_fixture).unwrap();
    assert_eq!(saved.status, PreviousBundleStatus::RecoveryRequired);
    assert!(owner.run().is_err());
    assert!(owner.verified().is_err());
    assert_eq!(owner.recover_original_result().unwrap(), saved);
    assert!(collision.is_dir());
}
#[test]
fn missing_original_intent_or_head_is_not_fresh_preservation_or_a_capability() {
    for head in [false, true] {
        let f = Fixture::new();
        let parent = fixture_source(&f);
        let destination = destination(&f);
        let source = captured(&parent);
        let mut stage = f.stage(&archive(|_| {}));
        let mut preparation = prepared(&mut stage, &f);
        let mut owner = preparation
            .prepare_previous_source(source, destination)
            .unwrap();
        let receipt = owner.run_once(copy_fixture).unwrap();
        let db = rusqlite::Connection::open(f._dir.path().join("bundle.db")).unwrap();
        db.pragma_update(None, "key", format!("x'{}'", "47".repeat(32)))
            .unwrap();
        db.pragma_update(None, "foreign_keys", "OFF").unwrap();
        if head {
            db.execute("DELETE FROM projections WHERE projection_key='application.release-previous-bundle.v1'",[]).unwrap();
        } else {
            db.execute(
                "DELETE FROM commands WHERE command_id=?1",
                [format!(
                    "release-preservation:{}:intent",
                    receipt.request_id
                )],
            )
            .unwrap();
        }
        assert!(f
            .service()
            .inspect_previous_bundle(receipt.request_id)
            .is_err());
        assert!(owner.recover_original_result().is_err());
        assert!(owner.verified().is_err());
    }
}
#[test]
fn changed_core_before_original_reservation_produces_no_tree_or_receipt() {
    let f = Fixture::new();
    let parent = fixture_source(&f);
    let destination = destination(&f);
    let source = captured(&parent);
    let mut stage = f.stage(&archive(|_| {}));
    let mut preparation = prepared(&mut stage, &f);
    let mut owner = preparation
        .prepare_previous_source(source, destination)
        .unwrap();
    let authority = ExecutionAuthority::new(&f.store);
    authority
        .begin_core("replacement", authority.snapshot().unwrap().revision)
        .unwrap();
    assert!(owner.run_once(copy_fixture).is_err());
    assert!(owner.tree.is_none());
    assert!(f
        .service()
        .inspect_previous_bundle(owner.request_id())
        .unwrap()
        .is_none());
}
