//! Real Store/base/current-Core join only. No positive installed-owner fixture
//! is synthesized: loaded-image, codesign and helper qualification remain open.
use super::*;
use codeswitch_storage::{RetainedApplicationLock, RetainedApplicationLockLease};
use std::{fs, os::unix::fs::PermissionsExt};

struct Fixture {
    _directory: tempfile::TempDir,
    store: Store,
    core: CoreSession,
    lease: RetainedApplicationLockLease,
}
impl Fixture {
    fn new() -> Self {
        let directory = tempfile::Builder::new()
            .permissions(fs::Permissions::from_mode(0o700))
            .tempdir()
            .unwrap();
        let root = directory.path().canonicalize().unwrap();
        let lock = RetainedApplicationLock::acquire(&root).unwrap();
        let lease = lock.lease().unwrap();
        let store = Store::open(root.join("projects.db"), &[0x6d; 32]).unwrap();
        {
            let guard = store.dispatch_guard().unwrap();
            let base = store.release_base_with_dispatch(&guard, &lease).unwrap();
            let creation = store.take_fresh_creation(&guard).unwrap();
            store
                .prepare_release_cohort_enrollment(&guard, base, creation)
                .unwrap()
                .persist(&guard)
                .unwrap();
        }
        let core = ExecutionAuthority::new(&store)
            .begin_core("cohort-original-core", 0)
            .unwrap()
            .session;
        Self {
            _directory: directory,
            store,
            core,
            lease,
        }
    }
    fn gate(&self) -> IdentityGate<'_> {
        IdentityGate {
            store: IdentityStore::Borrowed(&self.store),
            instance: self.core.instance(),
            generation: self.core.generation(),
            stop: ArtifactStageStop::default(),
            deadline: Instant::now() + Duration::from_secs(60),
        }
    }
    fn cohort(&self, guard: &DispatchGuard<'_>) -> CurrentReleaseCohort<'_, '_> {
        let base = self
            .store
            .release_base_with_dispatch(guard, &self.lease)
            .unwrap();
        self.store.current_release_cohort(guard, base).unwrap()
    }
}

#[test]
fn actual_current_cohort_join_requires_same_store_despite_equal_key_and_cohort() {
    let a = Fixture::new();
    let b = Fixture::new();
    let gate = a.gate();
    let held = a.store.dispatch_guard().unwrap();
    let foreign = b.store.dispatch_guard().unwrap();
    let cohort = a.cohort(&held);
    let other = b.cohort(&foreign);
    let expected = cohort.cohort_id_with_dispatch(&a.store, &held).unwrap();
    assert_eq!(
        other.cohort_id_with_dispatch(&b.store, &foreign).unwrap(),
        expected
    );
    assert_eq!(
        gate.rollout_id_with_dispatch(&held, &cohort).unwrap(),
        expected
    );
    assert!(gate.rollout_id_with_dispatch(&held, &other).is_err());
    assert!(gate.rollout_id_with_dispatch(&foreign, &cohort).is_err());
    a.store.validate_dispatch_guard(&held).unwrap();
}

#[test]
fn saved_enrollment_does_not_override_original_stop_deadline_or_core() {
    let f = Fixture::new();
    let mut gate = f.gate();
    {
        let held = f.store.dispatch_guard().unwrap();
        let cohort = f.cohort(&held);
        gate.stop.cancel();
        assert!(gate.rollout_id_with_dispatch(&held, &cohort).is_err());
        gate.stop = ArtifactStageStop::default();
        gate.deadline = Instant::now();
        assert!(gate.rollout_id_with_dispatch(&held, &cohort).is_err());
        assert!(f.store.inspect_release_cohort(&held).unwrap().historical);
    }
    gate.deadline = Instant::now() + Duration::from_secs(60);
    let revision = ExecutionAuthority::new(&f.store)
        .snapshot()
        .unwrap()
        .revision;
    ExecutionAuthority::new(&f.store)
        .begin_core("cohort-replacement-core", revision)
        .unwrap();
    let held = f.store.dispatch_guard().unwrap();
    let cohort = f.cohort(&held);
    assert!(gate.rollout_id_with_dispatch(&held, &cohort).is_err());
    assert!(f.store.inspect_release_cohort(&held).unwrap().historical);
}

#[test]
fn retained_restore_selection_evidence_refuses_join_without_erasing_history() {
    let f = Fixture::new();
    let gate = f.gate();
    let held = f.store.dispatch_guard().unwrap();
    let cohort = f.cohort(&held);
    let saved = f.store.inspect_release_cohort(&held).unwrap();
    fs::create_dir(f.lease.root_path().join("restored-stores")).unwrap();
    assert!(gate.rollout_id_with_dispatch(&held, &cohort).is_err());
    assert_eq!(f.store.inspect_release_cohort(&held).unwrap(), saved);
    assert!(!saved.installation_available);
}
