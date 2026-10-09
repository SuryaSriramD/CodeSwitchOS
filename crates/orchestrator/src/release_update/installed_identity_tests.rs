//! Negative native Store/gate and fixed recipe fixtures only. No current app,
//! codesign process, real signed bundle, backup or installation is exercised.
use super::*;
use std::{cell::Cell, os::unix::fs::PermissionsExt};
fn store() -> (tempfile::TempDir, Store, CoreSession) {
    let directory = tempfile::Builder::new()
        .permissions(std::fs::Permissions::from_mode(0o700))
        .tempdir()
        .unwrap();
    let store = Store::open(directory.path().join("identity.db"), &[93; 32]).unwrap();
    let core = ExecutionAuthority::new(&store)
        .begin_core("identity-core", 0)
        .unwrap()
        .session;
    (directory, store, core)
}
#[test]
fn production_unprovisioned_trust_refuses_before_current_app_or_process_work() {
    let (_directory, store, core) = store();
    let before = store.load_projection(crate::execution::KEY).unwrap();
    let error = InstalledIdentityVerifier::prepare(&store, &core, Uuid::new_v4())
        .err()
        .expect("production trust stays absent");
    assert!(error.to_string().contains("no native bundle publisher"));
    assert_eq!(
        store.load_projection(crate::execution::KEY).unwrap(),
        before
    );
}
#[test]
fn original_core_stop_and_deadline_refuse_before_any_guarded_callback() {
    let (_directory, store, core) = store();
    let mut gate = IdentityGate {
        store: IdentityStore::Borrowed(&store),
        instance: core.instance(),
        generation: core.generation(),
        stop: ArtifactStageStop::default(),
        deadline: Instant::now() + Duration::from_secs(3),
    };
    let calls = Cell::new(0);
    gate.run(|| {
        calls.set(calls.get() + 1);
        Ok(())
    })
    .unwrap();
    gate.stop.cancel();
    assert!(gate
        .run(|| {
            calls.set(calls.get() + 1);
            Ok(())
        })
        .is_err());
    gate.stop = ArtifactStageStop::default();
    gate.deadline = Instant::now();
    assert!(gate
        .run(|| {
            calls.set(calls.get() + 1);
            Ok(())
        })
        .is_err());
    gate.deadline = Instant::now() + Duration::from_secs(3);
    let revision = ExecutionAuthority::new(&store).snapshot().unwrap().revision;
    ExecutionAuthority::new(&store)
        .begin_core("replacement-core", revision)
        .unwrap();
    assert!(gate
        .run(|| {
            calls.set(calls.get() + 1);
            Ok(())
        })
        .is_err());
    assert_eq!(calls.get(), 1);
}
#[test]
fn fixed_requirement_configuration_uses_native_team_and_exact_app_helper_identity() {
    static PUBLISHER: super::super::NativeBundlePublisher = super::super::NativeBundlePublisher {
        team: "ABCDEFGHIJ",
        helper_identifier: "dev.codeswitchos.runner",
    };
    let publisher = NativeBundleTrust::pinned(&PUBLISHER).observation().unwrap();
    let version = ReleaseVersion {
        major: 0,
        minor: 1,
        patch: 0,
    };
    for step in 0..2 {
        let (tool, args, output) = bundle_commands::configuration_for(
            &version,
            &publisher,
            std::path::Path::new("/disposable-fixture"),
            step,
        )
        .unwrap();
        assert_eq!(tool, 0);
        assert!(output.is_empty());
        let at = args.iter().position(|a| a == "-R").unwrap();
        assert_eq!(args[at + 1], publisher.requirement(step == 1));
        assert!(args[at + 1].contains("certificate leaf[subject.OU] = \"ABCDEFGHIJ\""));
        assert_eq!(
            args.last().unwrap(),
            if step == 0 {
                "/disposable-fixture/CodeSwitchOS.app"
            } else {
                "/disposable-fixture/CodeSwitchOS.app/Contents/MacOS/codeswitch-runner-sidecar"
            }
        );
        assert!(!args.iter().any(|a| a == "--sign" || a == "--display"));
    }
}

#[test]
fn owned_service_gate_keeps_exact_store_and_refuses_replaced_original_core() {
    let (_directory, store, core) = store();
    let service = Arc::new(CoordinatorService::new(store));
    let weak = Arc::downgrade(&service);
    let original_store = &service.store as *const Store;
    let gate = IdentityGate {
        store: IdentityStore::Owned(Arc::clone(&service)),
        instance: core.instance(),
        generation: core.generation(),
        stop: ArtifactStageStop::default(),
        deadline: Instant::now() + Duration::from_secs(3),
    };
    drop(service);
    assert_eq!(gate.store.get() as *const Store, original_store);
    gate.run(|| Ok(())).unwrap();
    weak.upgrade().unwrap().begin_execution_lifecycle().unwrap();
    let entered = Cell::new(false);
    assert!(gate
        .run(|| {
            entered.set(true);
            Ok(())
        })
        .is_err());
    assert!(!entered.get());
    drop(gate);
    assert!(weak.upgrade().is_none());
}

#[test]
fn same_original_dispatch_reuses_the_guard_and_foreign_store_never_enters() {
    let (_directory, store, core) = store();
    let (_other_directory, other, _) = self::store();
    let gate = IdentityGate {
        store: IdentityStore::Borrowed(&store),
        instance: core.instance(),
        generation: core.generation(),
        stop: ArtifactStageStop::default(),
        deadline: Instant::now() + Duration::from_secs(3),
    };
    let held = store.dispatch_guard().unwrap();
    let foreign = other.dispatch_guard().unwrap();
    let calls = Cell::new(0);
    assert!(gate
        .run_with_dispatch(&foreign, || {
            calls.set(calls.get() + 1);
            Ok(())
        })
        .is_err());
    // Success while the original guard is retained proves this path does not
    // recursively acquire the normal dispatcher and wait on its own lock.
    gate.run_with_dispatch(&held, || {
        calls.set(calls.get() + 1);
        Ok(())
    })
    .unwrap();
    assert_eq!(calls.get(), 1);
    store.validate_dispatch_guard(&held).unwrap();
}

#[test]
fn held_original_dispatch_does_not_override_stop_expiry_or_replaced_core() {
    let (_directory, store, core) = store();
    let mut gate = IdentityGate {
        store: IdentityStore::Borrowed(&store),
        instance: core.instance(),
        generation: core.generation(),
        stop: ArtifactStageStop::default(),
        deadline: Instant::now() + Duration::from_secs(3),
    };
    let calls = Cell::new(0);
    let check = |gate: &IdentityGate<'_>, held: &DispatchGuard<'_>| {
        assert!(gate
            .run_with_dispatch(held, || {
                calls.set(calls.get() + 1);
                Ok(())
            })
            .is_err());
    };
    {
        let held = store.dispatch_guard().unwrap();
        gate.stop.cancel();
        check(&gate, &held);
        gate.stop = ArtifactStageStop::default();
        gate.deadline = Instant::now();
        check(&gate, &held);
        store.validate_dispatch_guard(&held).unwrap();
    }
    gate.deadline = Instant::now() + Duration::from_secs(3);
    let revision = ExecutionAuthority::new(&store).snapshot().unwrap().revision;
    ExecutionAuthority::new(&store)
        .begin_core("replacement-held-identity-core", revision)
        .unwrap();
    let held = store.dispatch_guard().unwrap();
    check(&gate, &held);
    assert_eq!(calls.get(), 0);
}
