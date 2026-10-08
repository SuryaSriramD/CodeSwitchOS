use super::*;
use codeswitch_storage::BackupError;
use std::{
    fs,
    os::unix::fs::PermissionsExt,
    path::{Path, PathBuf},
};

fn directory(path: &Path) -> PathBuf {
    fs::create_dir(path).unwrap();
    fs::set_permissions(path, fs::Permissions::from_mode(0o700)).unwrap();
    path.canonicalize().unwrap()
}
fn owners() -> (tempfile::TempDir, ApplicationOwnership, PathBuf, PathBuf) {
    let temporary = tempfile::tempdir().unwrap();
    let base = directory(&temporary.path().join("base"));
    let restored = directory(&base.join("restored-stores"));
    let selected = directory(&restored.join(uuid::Uuid::new_v4().to_string()));
    let owners = ApplicationOwnership {
        selected: Some(RetainedApplicationLock::acquire(&selected).unwrap()),
        base: RetainedApplicationLock::acquire(&base).unwrap(),
    };
    (temporary, owners, base, selected)
}
fn busy(path: &Path) {
    assert!(matches!(
        RetainedApplicationLock::acquire(path),
        Err(BackupError::Busy)
    ));
}

#[test]
fn detached_clone_retains_both_original_locks_after_runtime_owners_drop() {
    let (_temporary, owners, base, selected) = owners();
    let original = owners.lease().unwrap();
    let detached = original.try_clone().unwrap();
    drop(original);
    drop(owners);
    busy(&base);
    busy(&selected);
    let (entered, observed) = std::sync::mpsc::channel();
    let (release, waiting) = std::sync::mpsc::channel();
    let job = std::thread::spawn(move || {
        let _original_custody = detached;
        entered.send(()).unwrap();
        waiting
            .recv_timeout(std::time::Duration::from_secs(2))
            .unwrap();
    });
    observed
        .recv_timeout(std::time::Duration::from_secs(2))
        .unwrap();
    busy(&base);
    busy(&selected);
    release.send(()).unwrap();
    job.join().unwrap();
    let _new_base = RetainedApplicationLock::acquire(&base).unwrap();
    let _new_selected = RetainedApplicationLock::acquire(&selected).unwrap();
}

#[test]
fn experiment_resources_retain_both_leases_without_opening_any_native_runtime() {
    let (_temporary, owners, base, selected) = owners();
    let resources = owners
        .lease()
        .unwrap()
        .into_experiment_resources(selected.clone());
    drop(owners);
    busy(&base);
    busy(&selected);
    drop(resources);
    let _new_base = RetainedApplicationLock::acquire(&base).unwrap();
    let _new_selected = RetainedApplicationLock::acquire(&selected).unwrap();
}

#[test]
fn each_sealed_lease_verifies_its_exact_original_directory() {
    let (_temporary, owners, base, selected) = owners();
    let lease = owners.lease().unwrap();
    let ApplicationLockLease::Retained {
        base: base_lease,
        selected: selected_lease,
    } = lease
    else {
        panic!("production acquisition returned a legacy fixture");
    };
    base_lease.verify_root(&base).unwrap();
    let selected_lease = selected_lease.unwrap();
    selected_lease.verify_root(&selected).unwrap();
    assert!(base_lease.verify_root(&selected).is_err());
    assert!(selected_lease.verify_root(&base).is_err());
}

#[test]
fn legacy_fixture_conversion_is_explicitly_distinct_from_original_custody() {
    let temporary = tempfile::tempdir().unwrap();
    let file = fs::File::create(temporary.path().join("legacy-fixture")).unwrap();
    let lease: ApplicationLockLease = file.into();
    assert!(matches!(lease, ApplicationLockLease::LegacyFixture(_)));
    assert!(matches!(
        lease.try_clone().unwrap(),
        ApplicationLockLease::LegacyFixture(_)
    ));
}
