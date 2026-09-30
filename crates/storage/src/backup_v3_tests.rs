//! Restore compatibility and exact, inspection-only managed-root provenance.
use super::*;

pub(super) fn rewrite_manifest(package: &Path, change: impl FnOnce(&mut Manifest)) {
    let path = package.join("manifest.enc");
    let mut manifest =
        codec::decode_manifest(&KEY, &fs::read(&path).unwrap(), &mut || Ok(())).unwrap();
    change(&mut manifest);
    fs::write(
        path,
        codec::encode_manifest(&KEY, &manifest, &mut || Ok(())).unwrap(),
    )
    .unwrap();
}
fn access(f: &Fixture) -> OfflineBackupAccess {
    OfflineBackupAccess::open_existing_key(&f.app, BackupOptions::default(), || {
        Ok(Zeroizing::new(KEY))
    })
    .unwrap()
}
fn restore(f: &Fixture, package: &Path, name: &str) -> PathBuf {
    let path = f.base.join(name);
    restore_backup_to_new(
        package,
        &path,
        &KEY,
        Uuid::new_v4(),
        BackupOptions::default(),
    )
    .unwrap();
    path
}
fn seed_roots(f: &Fixture) {
    for kind in ManagedRootKind::ALL {
        let root = f.app.join(kind.directory_name());
        private(&root);
        private(&root.join("unknown-history"));
        fs::write(root.join("unknown-history/result.bin"), [0, 255, 3, 16]).unwrap();
        fs::write(root.join("run.sh"), b"#!/bin/sh\nexit 0\n").unwrap();
        fs::set_permissions(root.join("run.sh"), fs::Permissions::from_mode(0o700)).unwrap();
        symlink("/etc/passwd", root.join("outside")).unwrap();
    }
}
#[test]
fn all_three_roots_roundtrip_unknown_files_and_exact_records_without_backup_volume() {
    let f = Fixture::new();
    seed_roots(&f);
    let catalogue = json!({"copies":[
        {"id":"agent:known","projectId":PROJECT,"root":f.app.join("workspaces/unknown-history")},
        {"id":"agent:forged","projectId":PROJECT,"root":"/old-unverified-machine/workspaces/unknown-history"},
        {"id":"agent:sibling","projectId":PROJECT,"root":format!("{}-other/unknown-history",f.app.join("workspaces").display())}
    ]});
    let integration = json!({"view":{"id":"integration:known","projectId":PROJECT,"candidatePath":f.app.join("peer-integrations/unknown-history")}});
    {
        let store = Store::open(f.app.join("projects.db"), &KEY).unwrap();
        store
            .commit(
                "project.managed-agent-copies.v1",
                0,
                "catalogue",
                &catalogue,
                &[],
            )
            .unwrap();
        store
            .commit(
                &format!("project.peer-integration.v1.{PROJECT}"),
                0,
                "integration",
                &integration,
                &[],
            )
            .unwrap();
    }
    let package = f.package();
    let summary = inspect_backup(&package, &KEY, BackupOptions::default()).unwrap();
    assert_eq!(summary.format_version, 3);
    assert_eq!(summary.managed_roots.len(), 3);
    for root in &summary.managed_roots {
        assert!(root.included);
        assert_eq!(root.entry_count, 4);
        assert_eq!(root.plaintext_bytes, 21);
    }
    assert!(!summary.execution_available);
    let restored = restore(&f, &package, "restored");
    let owner = access(&f);
    let active = owner.activate_restored(&restored, Uuid::new_v4()).unwrap();
    fs::rename(&package, f.base.join("disconnected-package")).unwrap();
    fs::rename(&restored, f.base.join("disconnected-restored-package")).unwrap();
    for kind in ManagedRootKind::ALL {
        // Old locations are deliberately unavailable. Inspection must use only
        // the native fixed root inside the sealed generation.
        fs::rename(
            f.app.join(kind.directory_name()),
            f.base.join(format!("source-{}", kind.directory_name())),
        )
        .unwrap();
        assert_eq!(
            owner
                .read_restored_root_file(active.id, kind, "unknown-history/result.bin")
                .unwrap(),
            [0, 255, 3, 16]
        );
        assert!(owner
            .read_restored_root_file(active.id, kind, "outside")
            .is_err());
        assert!(owner
            .list_restored_root_directory(active.id, kind, "outside", None)
            .is_err());
        for bad in [
            "../projects.db",
            "/etc/passwd",
            "unknown-history/../../projects.db",
        ] {
            assert!(owner.read_restored_root_file(active.id, kind, bad).is_err());
        }
        let listing = owner
            .list_restored_root_directory(active.id, kind, "", None)
            .unwrap();
        assert_eq!(listing.entries.len(), 3);
        assert_eq!(
            listing
                .entries
                .iter()
                .find(|e| e.name == "outside")
                .unwrap()
                .kind,
            RestoredEntryKind::Symlink
        );
        assert_eq!(
            fs::metadata(active.directory.join(kind.directory_name()).join("run.sh"))
                .unwrap()
                .permissions()
                .mode()
                & 0o111,
            0o100
        );
    }
    let view = owner.inspect_restored_generation(active.id).unwrap();
    assert_eq!(view.root_mappings.len(), 3);
    assert!(view.artifacts.iter().all(|a| a.inspection_only));
    assert!(view.copies[0].restored_root.is_some());
    assert!(view.copies[1].restored_root.is_none());
    assert!(view.copies[2].restored_root.is_none());
    assert_eq!(
        view.artifacts
            .iter()
            .find(|a| a.record_id.as_deref() == Some("integration:known"))
            .unwrap()
            .restored_root,
        Some(active.directory.join("peer-integrations/unknown-history"))
    );
    for path in [
        f.app.join("projects.db"),
        active.directory.join("projects.db"),
    ] {
        let store = Store::open(path, &KEY).unwrap();
        assert_eq!(
            store
                .load_projection("project.managed-agent-copies.v1")
                .unwrap()
                .unwrap()
                .value,
            catalogue
        );
        assert_eq!(
            store
                .load_projection(&format!("project.peer-integration.v1.{PROJECT}"))
                .unwrap()
                .unwrap()
                .value,
            integration
        );
    }
}
#[test]
fn repeated_backup_preserves_original_aliases_without_rewriting_saved_catalogue() {
    let f = Fixture::new();
    seed_roots(&f);
    let catalogue = json!({"copies":[{"id":"agent:original","projectId":PROJECT,"root":f.app.join("workspaces/unknown-history")}]});
    {
        let store = Store::open(f.app.join("projects.db"), &KEY).unwrap();
        store
            .commit(
                "project.managed-agent-copies.v1",
                0,
                "catalogue",
                &catalogue,
                &[],
            )
            .unwrap();
    }
    let package = f.package();
    let restored = restore(&f, &package, "restored");
    let owner = access(&f);
    let first = owner.activate_restored(&restored, Uuid::new_v4()).unwrap();
    drop(owner);
    fs::rename(&package, f.base.join("removed-original-package")).unwrap();
    fs::rename(&restored, f.base.join("removed-original-restore")).unwrap();
    let second_package = f.base.join("second-package");
    let mut selected = access(&f).select_active_store().unwrap();
    selected
        .write_package(Uuid::new_v4(), &second_package)
        .unwrap();
    drop(selected);
    let second_restore = restore(&f, &second_package, "second-restored");
    let owner = access(&f);
    let second = owner
        .activate_restored(&second_restore, Uuid::new_v4())
        .unwrap();
    let view = owner.inspect_restored_generation(second.id).unwrap();
    assert_eq!(view.root_mappings.len(), 6);
    assert_eq!(
        view.copies[0].saved_root,
        f.app.join("workspaces/unknown-history")
    );
    assert_eq!(
        view.copies[0].restored_root,
        Some(second.directory.join("workspaces/unknown-history"))
    );
    assert!(view
        .root_mappings
        .iter()
        .any(|m| m.source_prefix == first.directory.join("workspaces")));
    let store = Store::open(second.directory.join("projects.db"), &KEY).unwrap();
    assert_eq!(
        store
            .load_projection("project.managed-agent-copies.v1")
            .unwrap()
            .unwrap()
            .value,
        catalogue
    );
}
#[test]
fn directory_pages_are_bounded_and_reject_changed_or_cross_root_cursors() {
    let f = Fixture::new();
    for kind in ManagedRootKind::ALL {
        private(&f.app.join(kind.directory_name()));
    }
    for index in 0..205 {
        fs::write(f.app.join(format!("workspaces/file-{index:03}")), b"saved").unwrap();
    }
    let package = f.package();
    let restored = restore(&f, &package, "restored");
    let owner = access(&f);
    let active = owner.activate_restored(&restored, Uuid::new_v4()).unwrap();
    let page = owner
        .list_restored_root_directory(active.id, ManagedRootKind::Workspaces, "", None)
        .unwrap();
    assert_eq!(page.entries.len(), 200);
    let cursor = page.next_cursor.unwrap();
    let next = owner
        .list_restored_root_directory(active.id, ManagedRootKind::Workspaces, "", Some(&cursor))
        .unwrap();
    assert_eq!(next.entries.len(), 5);
    assert_eq!(next.entries[0].name, "file-200");
    assert!(next.next_cursor.is_none());
    assert!(owner
        .list_restored_root_directory(
            active.id,
            ManagedRootKind::PeerIntegrations,
            "",
            Some(&cursor)
        )
        .is_err());
    fs::write(active.directory.join("workspaces/file-204"), b"newer file").unwrap();
    assert!(matches!(
        owner.list_restored_root_directory(
            active.id,
            ManagedRootKind::Workspaces,
            "",
            Some(&cursor)
        ),
        Err(BackupError::Drift)
    ));
}
#[test]
fn every_root_is_authenticated_and_source_drift_is_rejected() {
    for kind in ManagedRootKind::ALL {
        let f = Fixture::new();
        seed_roots(&f);
        let changed = f.app.join(kind.directory_name()).join("run.sh");
        let hook = once_at("before_seal", move || {
            fs::write(&changed, b"changed").unwrap()
        });
        assert!(matches!(
            f.owner()
                .write_package(Uuid::new_v4(), f.base.join("must-not-publish")),
            Err(BackupError::Drift)
        ));
        hook.assert_ran();
        drop(hook);
        assert!(!f.base.join("must-not-publish").exists());
        let package = f.package();
        mutate(&package.join(kind.archive_name()));
        assert!(inspect_backup(&package, &KEY, BackupOptions::default()).is_err());
        assert!(restore_backup_to_new(
            &package,
            f.base.join("must-not-restore"),
            &KEY,
            Uuid::new_v4(),
            BackupOptions::default()
        )
        .is_err());
        assert!(!f.base.join("must-not-restore").exists());
    }
}
#[test]
fn root_archive_substitution_is_rejected_even_with_updated_authenticated_digest() {
    let f = Fixture::new();
    seed_roots(&f);
    let package = f.package();
    fs::copy(
        package.join("workspaces.enc"),
        package.join("peer-integrations.enc"),
    )
    .unwrap();
    rewrite_manifest(&package, |m| {
        let archive = m
            .managed_roots
            .iter()
            .find(|r| r.kind == ManagedRootKind::Workspaces)
            .unwrap()
            .archive
            .clone();
        m.managed_roots
            .iter_mut()
            .find(|r| r.kind == ManagedRootKind::PeerIntegrations)
            .unwrap()
            .archive = archive;
    });
    assert!(inspect_backup(&package, &KEY, BackupOptions::default()).is_err());
}
#[test]
fn actual_v2_archive_still_reads_activates_and_supports_inspection() {
    let f = Fixture::new();
    private(&f.app.join("workspaces"));
    fs::write(f.app.join("workspaces/legacy"), b"legacy bytes").unwrap();
    let package = f.package();
    let mut manifest = codec::decode_manifest(
        &KEY,
        &fs::read(package.join("manifest.enc")).unwrap(),
        &mut || Ok(()),
    )
    .unwrap();
    fs::remove_file(package.join("workspaces.enc")).unwrap();
    let budget = Budget::new(BackupOptions::default()).unwrap();
    let captured = workspaces::capture_root(
        &Directory::open(&f.app).unwrap(),
        &Directory::open(&package).unwrap(),
        workspaces::ArchiveContext {
            key: &KEY,
            request: manifest.request_id,
            budget: &budget,
        },
        ManagedRootKind::Workspaces,
        false,
        workspaces::CaptureLimits::default(),
    )
    .unwrap()
    .unwrap();
    manifest.version = 2;
    manifest.workspaces = Some(captured.record);
    manifest.managed_roots.clear();
    fs::write(
        package.join("manifest.enc"),
        codec::encode_manifest(&KEY, &manifest, &mut || Ok(())).unwrap(),
    )
    .unwrap();
    assert_eq!(
        inspect_backup(&package, &KEY, BackupOptions::default())
            .unwrap()
            .format_version,
        2
    );
    let restored = restore(&f, &package, "restored");
    let owner = access(&f);
    let active = owner.activate_restored(&restored, Uuid::new_v4()).unwrap();
    assert_eq!(
        owner
            .read_restored_managed_file(active.id, "legacy")
            .unwrap(),
        b"legacy bytes"
    );
    assert_eq!(
        owner
            .inspect_restored_generation(active.id)
            .unwrap()
            .root_mappings
            .len(),
        1
    );
    // Emulate the original activation receipt schema. It has no prefix map;
    // recover exact provenance from the locally retained authenticated package.
    let receipt_path = active.directory.join("activation.enc");
    let mut receipt: serde_json::Value =
        codec::decode_activation(&KEY, &fs::read(&receipt_path).unwrap(), &mut || Ok(())).unwrap();
    receipt["version"] = json!(1);
    receipt.as_object_mut().unwrap().remove("root_mappings");
    let bytes = codec::encode_activation(&KEY, &receipt, &mut || Ok(())).unwrap();
    fs::write(receipt_path, &bytes).unwrap();
    fs::write(f.app.join("active-store.enc"), bytes).unwrap();
    fs::rename(&package, f.base.join("disconnected-v2")).unwrap();
    fs::rename(&restored, f.base.join("disconnected-v2-restore")).unwrap();
    assert_eq!(
        owner
            .inspect_restored_generation(active.id)
            .unwrap()
            .root_mappings[0]
            .source_prefix,
        f.app.join("workspaces")
    );
    assert_eq!(
        owner
            .read_restored_managed_file(active.id, "legacy")
            .unwrap(),
        b"legacy bytes"
    );
}
#[test]
fn managed_root_descriptors_bound_aliases_and_require_exact_source_and_counts() {
    let f = Fixture::new();
    seed_roots(&f);
    let package = f.package();
    let original = codec::decode_manifest(
        &KEY,
        &fs::read(package.join("manifest.enc")).unwrap(),
        &mut || Ok(()),
    )
    .unwrap();
    let mut allowed = original.clone();
    allowed.managed_roots[0].source_aliases = (0..64)
        .map(|i| format!("/historical-{i}/workspaces"))
        .collect();
    assert!(codec::encode_manifest(&KEY, &allowed, &mut || Ok(())).is_ok());
    allowed.managed_roots[0]
        .source_aliases
        .push("/historical-overflow/workspaces".into());
    assert!(matches!(
        codec::encode_manifest(&KEY, &allowed, &mut || Ok(())),
        Err(BackupError::LimitExceeded)
    ));
    for prefix in ["/tmp/../workspaces", "/tmp/workspaces\0", "/tmp/wrong-root"] {
        let mut changed = original.clone();
        changed.managed_roots[0].source_aliases = vec![prefix.into()];
        assert!(codec::encode_manifest(&KEY, &changed, &mut || Ok(())).is_err());
    }
    let mut overlap = original.clone();
    overlap.managed_roots[0].source_aliases = vec![format!(
        "{}/nested/workspaces",
        overlap.managed_roots[0].source_prefix
    )];
    assert!(codec::encode_manifest(&KEY, &overlap, &mut || Ok(())).is_err());
    rewrite_manifest(&package, |m| {
        m.managed_roots[0].source_prefix = "/forged-native-location/workspaces".into()
    });
    assert!(inspect_backup(&package, &KEY, BackupOptions::default()).is_err());
    fs::write(
        package.join("manifest.enc"),
        codec::encode_manifest(&KEY, &original, &mut || Ok(())).unwrap(),
    )
    .unwrap();
    rewrite_manifest(&package, |m| m.managed_roots[0].entry_count += 1);
    assert!(inspect_backup(&package, &KEY, BackupOptions::default()).is_err());
}
#[test]
fn remaining_aggregate_capture_budget_stops_before_excess_content_is_written() {
    let f = Fixture::new();
    seed_roots(&f);
    let target = f.base.join("bounded-target");
    private(&target);
    let root = Directory::open(&f.app).unwrap();
    let target = Directory::open(&target).unwrap();
    let budget = Budget::new(BackupOptions::default()).unwrap();
    let limits = workspaces::CaptureLimits {
        entries: 100,
        plaintext_bytes: 2,
        archive_bytes: 1024,
    };
    assert!(matches!(
        workspaces::capture_root(
            &root,
            &target,
            workspaces::ArchiveContext {
                key: &KEY,
                request: Uuid::new_v4(),
                budget: &budget
            },
            ManagedRootKind::Workspaces,
            true,
            limits
        ),
        Err(BackupError::LimitExceeded)
    ));
    assert!(!target.path.join("workspaces.enc").exists());
    let limits = workspaces::CaptureLimits {
        entries: 100,
        plaintext_bytes: 100,
        archive_bytes: 24,
    };
    assert!(matches!(
        workspaces::capture_root(
            &root,
            &target,
            workspaces::ArchiveContext {
                key: &KEY,
                request: Uuid::new_v4(),
                budget: &budget
            },
            ManagedRootKind::Workspaces,
            true,
            limits
        ),
        Err(BackupError::LimitExceeded)
    ));
    assert_eq!(
        fs::metadata(target.path.join("workspaces.enc"))
            .unwrap()
            .len(),
        24
    );
}
